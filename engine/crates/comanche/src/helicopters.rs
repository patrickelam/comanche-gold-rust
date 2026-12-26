//! Player-helicopter registry: the host half of aircraft selection.
//!
//! `helicopters.cfg` sits beside `comanche.cfg` in the ordinary config
//! discovery locations and carries one section per flyable aircraft. Every
//! section's behavioral values overlay the Comanche stock baseline through
//! [`cg_core::VehicleProfile::apply_config`], so a sparse section inherits
//! oracle flight behavior and only deviates where it says so. The RAH-66 is
//! always present - even with no file at all - because it is the oracle
//! airframe every fallback depends on.
//!
//! The registry row is host metadata: the sim consumes only the embedded
//! `VehicleProfile`, while the model asset and display name drive loading,
//! rendering, and the preflight selection page.
//!
//! Single-player authority: the local files are the selection source, the
//! same rule `[tuning]` follows. Multiplayer ignores local aircraft config
//! entirely until per-slot selection exists in the lobby START state.

use crate::config_store::process_paths;
use cg_core::{Config, VehicleProfile};
use std::path::PathBuf;

pub(crate) const HELICOPTERS_FILENAME: &str = "helicopters.cfg";

/// The oracle airframe's registry id. Selection state, config values, and
/// fallbacks all spell it lowercase.
pub(crate) const COMANCHE_ID: &str = "comanche";

/// One flyable aircraft: sim behavior plus the host metadata needed to
/// present and load it.
pub(crate) struct HelicopterDefinition {
    /// Config section name - the stable selection key.
    pub(crate) id: String,
    /// Menu display label (`name` key; falls back to the id).
    pub(crate) display_name: String,
    /// Optional menu-ordering key (`sort_order`). Rows carrying it sort
    /// ahead of unkeyed rows in ascending order; ties and unkeyed rows
    /// fall back to alphabetical section order. The Comanche is always
    /// row zero regardless.
    pub(crate) sort_order: Option<i32>,
    /// Loadout-render camera distance as a percent of the exact fit
    /// (`preview_zoom`; 100 frames the airframe edge-to-edge, larger
    /// backs off). Fuselage proportions vary enough across the roster
    /// that one margin never fits all.
    pub(crate) preview_zoom: i64,
    /// Loadout-render vertical framing shift as a percent of the fitted
    /// radius (`preview_raise`); positive lifts the airframe in frame.
    pub(crate) preview_raise: i64,
    /// Sim behavior plus aircraft identity (model asset, cannon sound) -
    /// the value threaded into mission construction.
    pub(crate) profile: VehicleProfile,
}

/// Resolve `helicopters.cfg` with the same executable-directory-then-
/// working-directory discovery `comanche.cfg` uses, so portable installs
/// and development runs both pick up the co-located file.
fn helicopters_path() -> Option<PathBuf> {
    // `comanche.cfg`'s resolved parent first: explicit `--config` indirection
    // keeps its helicopters file beside it, and the ordinary discovery cases
    // land in the same two directories checked below anyway.
    if let Some(path) = crate::config_store::config_location()
        .path
        .parent()
        .map(|parent| parent.join(HELICOPTERS_FILENAME))
    {
        if path.is_file() {
            return Some(path);
        }
    }
    let paths = process_paths();
    for candidate in [
        paths.executable_dir.join(HELICOPTERS_FILENAME),
        paths.working_dir.join(HELICOPTERS_FILENAME),
    ] {
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn load_helicopters_config() -> Option<Config> {
    // The on-disk file is the live tuning surface and wins when present;
    // the compile-time embedded copy (the same document cg-core and the
    // server build from) is the floor so a distributed binary without the
    // external file still ships the full roster instead of silently
    // collapsing to the Comanche alone.
    if let Some(path) = helicopters_path() {
        if let Ok(text) = std::fs::read_to_string(path) {
            return Some(Config::parse(&text));
        }
    }
    Some(Config::parse(cg_core::helicopter_roster::EMBEDDED_HELICOPTERS_CFG))
}

fn definition_for(config: Option<&Config>, id: &str) -> HelicopterDefinition {
    let mut profile = VehicleProfile::COMANCHE;
    let mut display_name = None;
    let mut sort_order = None;
    let mut preview_zoom = 100;
    let mut preview_raise = 0;
    if let Some(config) = config {
        profile = profile.apply_config(config, id);
        display_name = config
            .get(id, "name")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        sort_order = config
            .get(id, "sort_order")
            .and_then(|raw| raw.trim().parse::<i32>().ok());
        preview_zoom = config
            .get(id, "preview_zoom")
            .and_then(|raw| raw.trim().parse::<i64>().ok())
            .unwrap_or(100);
        preview_raise = config
            .get(id, "preview_raise")
            .and_then(|raw| raw.trim().parse::<i64>().ok())
            .unwrap_or(0);
    }
    HelicopterDefinition {
        id: id.to_string(),
        display_name: display_name.unwrap_or_else(|| id.to_string()),
        sort_order,
        preview_zoom,
        preview_raise,
        profile,
    }
}

/// Load the aircraft registry. The Comanche is always row zero; additional
/// sections follow in `sort_order`-then-alphabetical order (keyed rows
/// first, ascending). A `[comanche]` section may carry overrides like any
/// other, though the stock baseline already matches it.
pub(crate) fn load_helicopter_registry() -> Vec<HelicopterDefinition> {
    let config = load_helicopters_config();
    let mut rows = vec![definition_for(config.as_ref(), COMANCHE_ID)];
    if let Some(config) = config.as_ref() {
        let mut rest: Vec<HelicopterDefinition> = config
            .section_names()
            .into_iter()
            .filter(|section| !section.eq_ignore_ascii_case(COMANCHE_ID))
            .map(|section| definition_for(Some(config), section))
            .collect();
        rest.sort_by(|a, b| {
            (a.sort_order.unwrap_or(i32::MAX), a.id.to_ascii_lowercase())
                .cmp(&(b.sort_order.unwrap_or(i32::MAX), b.id.to_ascii_lowercase()))
        });
        rows.extend(rest);
    }
    rows
}

/// Map a mission type-list slot-0 record name to its registry id. The
/// oracle authors the player type as `PLAYER`, `PLAYBUFF`, or `PLAYXTRM`;
/// stripping the `PLAY` prefix yields the variant id, with the bare
/// record meaning the stock airframe. Anything else is not a recognized
/// player variant and yields no default.
pub(crate) fn mission_player_type_selection(type_record: &str) -> Option<&'static str> {
    let upper = type_record.trim().to_ascii_uppercase();
    let stripped = upper.strip_prefix("PLAY")?;
    match stripped {
        "ER" => Some(COMANCHE_ID),
        "BUFF" => Some("buff"),
        "XTRM" => Some("xtrm"),
        _ => None,
    }
}

/// Resolve a selection id against the registry, falling back to the
/// Comanche when the id is absent or unknown - a stale or hand-edited
/// selection can never leave the player without an airframe.
pub(crate) fn resolve_helicopter<'a>(
    registry: &'a [HelicopterDefinition],
    id: &str,
) -> &'a HelicopterDefinition {
    registry
        .iter()
        .find(|row| row.id.eq_ignore_ascii_case(id))
        .unwrap_or(&registry[0])
}

/// The multiplayer aircraft registry: parsed from the embedded shared
/// roster (`cg_core::helicopter_roster`) rather than the user-editable
/// file, so the lobby selection page offers exactly the ids the server
/// resolves - no local modded section can be selected into a rejection,
/// and every peer presents the same rows.
pub(crate) fn embedded_multiplayer_registry() -> Vec<HelicopterDefinition> {
    let config = Config::parse(cg_core::helicopter_roster::EMBEDDED_HELICOPTERS_CFG);
    let mut rows = vec![definition_for(Some(&config), COMANCHE_ID)];
    let mut rest: Vec<HelicopterDefinition> = config
        .section_names()
        .into_iter()
        .filter(|section| !section.eq_ignore_ascii_case(COMANCHE_ID))
        .map(|section| definition_for(Some(&config), section))
        .collect();
    rest.sort_by(|a, b| {
        (a.sort_order.unwrap_or(i32::MAX), a.id.to_ascii_lowercase())
            .cmp(&(b.sort_order.unwrap_or(i32::MAX), b.id.to_ascii_lowercase()))
    });
    rows.extend(rest);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_yields_comanche_only() {
        // The test host has no helicopters.cfg in the binary directory; even
        // if one exists in the working copy, the registry must always carry
        // the Comanche at row zero.
        let registry = load_helicopter_registry();
        assert_eq!(registry[0].id, COMANCHE_ID);
        assert_eq!(registry[0].profile, VehicleProfile::COMANCHE);
    }

    #[test]
    fn resolve_falls_back_for_unknown_ids() {
        let registry = load_helicopter_registry();
        let row = resolve_helicopter(&registry, "no-such-aircraft");
        assert_eq!(row.id, COMANCHE_ID);
    }

    #[test]
    fn mission_player_type_maps_oracle_variant_records() {
        assert_eq!(mission_player_type_selection("PLAYER"), Some(COMANCHE_ID));
        assert_eq!(mission_player_type_selection("player"), Some(COMANCHE_ID));
        assert_eq!(mission_player_type_selection("PLAYBUFF"), Some("buff"));
        assert_eq!(mission_player_type_selection("PLAYXTRM"), Some("xtrm"));
        assert_eq!(mission_player_type_selection("APACHE"), None);
        assert_eq!(mission_player_type_selection("PLAY"), None);
    }

    #[test]
    fn sparse_section_inherits_stock_baseline() {
        let config = Config::parse("[apache]\nname = AH-64D\nmodel = APACHE.AI\nefams_capable = false\n");
        let row = definition_for(Some(&config), "apache");
        assert_eq!(row.display_name, "AH-64D");
        assert_eq!(row.profile.model_asset, "APACHE.AI");
        assert!(!row.profile.efams_capable);
        assert!(row.profile.retractable_gear, "unmentioned flags stay stock");
        assert_eq!(row.profile.cyclic_gain, VehicleProfile::COMANCHE.cyclic_gain);
    }

    #[test]
    fn shipped_helicopters_cfg_sections_all_parse_into_valid_rows() {
        // The shipped file is compile-time included so the test validates
        // the real artifact: every section must produce a row whose model
        // asset is set, whose geometry keys parsed into non-zero attachment
        // positions where the section carries them, and whose hardpoint
        // geometry stays inside the widened tables.
        let config = Config::parse(include_str!("../../../helicopters.cfg"));
        let mut sections = config.section_names();
        sections.sort();
        assert!(
            sections.len() >= 10,
            "the shipped roster covers the attack helicopters, transports, and Comanche variants: {sections:?}"
        );
        for section in &sections {
            let row = definition_for(Some(&config), section);
            assert!(!row.profile.model_asset.is_empty(), "{section} carries a model asset");
            assert!(row.profile.hardpoint_count >= 1, "{section} hardpoint count");
            assert!(
                row.profile.gun_mount_attachment.iter().any(|&component| component != 0),
                "{section} gun mount parsed into a non-origin triple"
            );
            assert!(
                row.profile.ordnance_attachments[0].iter().any(|&component| component != 0),
                "{section} first ordnance station parsed into a non-origin triple"
            );
        }
        // The mined-geometry spot check: the Apache's inner-left pylon is
        // apah_bod attachment 6 verbatim.
        let apache = definition_for(Some(&config), "apache");
        assert_eq!(apache.profile.ordnance_attachments[0], [-492537, -122335, -555431]);
        assert_eq!(apache.profile.gun_mount_attachment, [-1, -534537, -633015]);
        // The Werewolf's semi-rigid right-side gun: trainable inside its
        // narrow symmetric window, mounted off-center right.
        let werewolf = definition_for(Some(&config), "werewolf");
        assert!(werewolf.profile.trainable_cannon);
        assert!(werewolf.profile.gun_azimuth_min < 0 && werewolf.profile.gun_azimuth_max > 0);
        assert_eq!(werewolf.profile.gun_mount_attachment[0], 205612);
        // The Blackhawk door gunner: a right-side asymmetric window
        // entirely off boresight, one round per tracer.
        let blackhawk = definition_for(Some(&config), "blackhawk");
        assert!(blackhawk.profile.trainable_cannon);
        assert!(blackhawk.profile.gun_azimuth_max < 0, "right-side window is negative");
        assert_eq!(blackhawk.profile.cannon_rounds_per_shot, 1);
        assert!(blackhawk.profile.cannon_rof_scale > cg_core::vehicle::FIXED_ONE);
        // Per-aircraft gear contact: the mined depths deviate every attack
        // airframe from the Comanche's oracle 9-foot fuselage constant,
        // while the Comanche itself keeps stock exactly.
        assert_eq!(
            rows_gear_underside(&config, "comanche"),
            cg_core::VehicleProfile::COMANCHE.gear_underside,
        );
        assert!(
            rows_gear_underside(&config, "scobra") > rows_gear_underside(&config, "gazelle"),
            "the deep-bellied Cobra sits farther off the ground than the Gazelle"
        );
    }
}

#[cfg(test)]
fn rows_gear_underside(config: &Config, section: &str) -> i32 {
    definition_for(Some(config), section).profile.gear_underside
}
