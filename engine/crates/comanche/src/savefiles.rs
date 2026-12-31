//! Host-side file IO for the `C3.SAV`/`C3.NAM` persistence pair.
//!
//! Oracle provenance: `savegame_file_write` 004c1a7e writes both files as
//! whole-image dumps whenever the in-game escape-menu shell unwinds
//! (mission exit, abort, restart, playback transitions); startup reads them
//! once in `menu_shell` init. The oracle writes into the game/install
//! directory - the host equivalent is the asset directory the PFF stack is
//! mounted from. Byte-format semantics live in `cg_core::savegame`; this
//! module is only the filesystem seam.

use cg_core::savegame::{CareerImage, PreferenceBlock};
use std::path::{Path, PathBuf};

pub(crate) const PREFERENCE_FILE_NAME: &str = "C3.SAV";
pub(crate) const CAREER_FILE_NAME: &str = "C3.NAM";

pub(crate) struct SaveFiles {
    pub(crate) prefs: PreferenceBlock,
    pub(crate) career: CareerImage,
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    crate::storage::read_file(path).ok()
}

/// Startup load: each file falls back independently to its clean-slate
/// default when missing or malformed (oversize `C3.SAV`, inexact `C3.NAM`),
/// matching the oracle accept/reject size rules in the format layer.
pub(crate) fn load(game_dir: &Path) -> SaveFiles {
    let prefs = read_file(&game_dir.join(PREFERENCE_FILE_NAME))
        .and_then(|bytes| PreferenceBlock::load(&bytes))
        .unwrap_or_else(PreferenceBlock::oracle_defaults);
    let career = read_file(&game_dir.join(CAREER_FILE_NAME))
        .and_then(|bytes| CareerImage::load(&bytes))
        .unwrap_or_else(CareerImage::new);
    SaveFiles { prefs, career }
}

/// Whole-image write of both files, mirroring the oracle's two
/// `file_write_whole` calls. Write failures are non-fatal - the oracle
/// treats persistence as opportunistic, and a read-only asset directory
/// must not kill the menu shell. Returns the failing paths for the caller
/// to log.
pub(crate) fn write(game_dir: &Path, files: &SaveFiles) -> Result<(), Vec<PathBuf>> {
    let mut failures = Vec::new();
    if crate::storage::write_file(&game_dir.join(PREFERENCE_FILE_NAME), &files.prefs.serialize())
        .is_err()
    {
        failures.push(game_dir.join(PREFERENCE_FILE_NAME));
    }
    if crate::storage::write_file(&game_dir.join(CAREER_FILE_NAME), &files.career.serialize())
        .is_err()
    {
        failures.push(game_dir.join(CAREER_FILE_NAME));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthetic round-trip through a temp directory: write both files,
    /// reload them, and verify byte-exact persistence of every field. All
    /// fixture data is constructed programmatically - no retail bytes.
    #[test]
    fn write_then_load_round_trip_in_temp_dir() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-savefiles-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut career = CareerImage::new();
        career.selected_pilot = 3;
        career.commit_pilot_name(3, b"Roundtrip");
        career.career_score[3] = 4242;
        career.mark_mission_beaten(3, 1, 1);
        career.mark_mission_beaten(3, 2, 5);
        let mut prefs = PreferenceBlock::oracle_defaults();
        prefs.bytes[7] = 3; // sound volume changed from the default 5
        prefs.bytes[13] = 6; // in-game music volume index
        prefs.bytes[39] = 6; // menu music volume index
        let files = SaveFiles {
            prefs,
            career: career.clone(),
        };

        write(&dir, &files).unwrap();

        // Exact oracle sizes on disk.
        assert_eq!(
            std::fs::metadata(dir.join(PREFERENCE_FILE_NAME))
                .unwrap()
                .len(),
            64
        );
        assert_eq!(
            std::fs::metadata(dir.join(CAREER_FILE_NAME)).unwrap().len(),
            1748
        );

        let loaded = load(&dir);
        assert_eq!(loaded.prefs, prefs);
        assert_eq!(loaded.prefs.sound_volume_index(), 3);
        assert_eq!(loaded.prefs.in_game_music_index(), 6);
        assert_eq!(loaded.prefs.menu_music_index(), 6);
        assert_eq!(loaded.career, career);
        assert_eq!(loaded.career.pilot_name(3), "Roundtrip");
        assert_eq!(
            loaded.career.grid_byte(3, 1, 1),
            cg_core::savegame::GRID_BEATEN
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    /// BAR0 row semantics operate directly on the persisted preference image:
    /// G/M/GA remain raw byte indices and cycle through the oracle 0..=7 row
    /// domain, so a later whole-image write needs no translation layer.
    #[test]
    fn preference_audio_indices_cycle_in_persistent_byte_image() {
        let mut prefs = PreferenceBlock::oracle_defaults();
        assert_eq!(prefs.sound_volume_index(), 5);
        assert_eq!(prefs.in_game_music_index(), 2);
        assert_eq!(prefs.menu_music_index(), 3);
        prefs.cycle_sound_volume(true);
        prefs.cycle_in_game_music(false);
        prefs.cycle_menu_music(true);
        assert_eq!(prefs.sound_volume_index(), 6);
        assert_eq!(prefs.in_game_music_index(), 1);
        assert_eq!(prefs.menu_music_index(), 4);
        let serialized = prefs.serialize();
        assert_eq!(serialized[7], 6);
        assert_eq!(serialized[13], 1);
        assert_eq!(serialized[39], 4);
    }

    /// Missing files fall back to defaults; malformed files are rejected
    /// per the size rules without disturbing the other file.
    #[test]
    fn load_falls_back_per_file() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-savefiles-fallback-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // No files at all: both default.
        let loaded = load(&dir);
        assert_eq!(loaded.prefs, PreferenceBlock::oracle_defaults());
        assert_eq!(loaded.career, CareerImage::new());

        // A truncated C3.NAM (wrong size) is rejected entirely, while a
        // short C3.SAV still overlays onto defaults.
        std::fs::write(dir.join(CAREER_FILE_NAME), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join(PREFERENCE_FILE_NAME), vec![7u8; 4]).unwrap();
        let loaded = load(&dir);
        assert_eq!(loaded.career, CareerImage::new());
        assert_eq!(&loaded.prefs.bytes[..4], &[7, 7, 7, 7]);
        assert_eq!(loaded.prefs.bytes[12], 2); // tail keeps oracle default

        std::fs::remove_dir_all(&dir).ok();
    }
}
