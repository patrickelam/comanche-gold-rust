use super::*;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

/// Rows visible on one generated user-mission page. The oracle file dialog
/// scrolled natively; the host browser expresses the same library in the
/// retail FONTMGR menu idiom, paging instead of adding a second input model.
const USER_MENU_ROWS_PER_PAGE: usize = 12;
const USER_MENU_RECORD: &str = "USER";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UserMissionSource {
    /// A PFF2 container selected as an opaque user-mission archive. Retail
    /// names these `.MRF`; cg-server exports the same container as `.PFF`.
    Archive(PathBuf),
    /// A directory containing loose `STEM.MIS`/companion files, used for
    /// cg-server mission-library exports copied into the frontend library.
    LooseDir(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserMissionEntry {
    pub(crate) stem: String,
    pub(crate) source_label: String,
    pub(crate) source: UserMissionSource,
}

pub(crate) struct UserMissionDiscovery {
    pub(crate) entries: Vec<UserMissionEntry>,
    pub(crate) errors: Vec<String>,
}

fn mission_stem_from_name(name: &str) -> Option<String> {
    if name.contains('/') || name.contains('\\') {
        return None;
    }
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() || !extension.eq_ignore_ascii_case("mis") {
        return None;
    }
    Some(stem.to_ascii_uppercase())
}

fn display_library_path(game_dir: &Path, path: &Path) -> String {
    path.strip_prefix(game_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn archive_mission_stems(path: &Path) -> Result<Vec<String>, cg_asset::PffError> {
    let file = File::open(path)?;
    let archive = cg_asset::Pff::open(BufReader::new(file))?;
    let mut stems = BTreeSet::new();
    for entry in archive.entries() {
        if let Some(stem) = mission_stem_from_name(&entry.name) {
            stems.insert(stem);
        }
    }
    Ok(stems.into_iter().collect())
}

fn stock_archive_name(file_name: &str) -> bool {
    matches!(
        file_name.to_ascii_uppercase().as_str(),
        "CGOLD.PFF" | "RESOURCE.PFF" | "KDV.PFF"
    )
}

fn scan_archive_dir(
    game_dir: &Path,
    dir: &Path,
    exclude_stock: bool,
    entries: &mut Vec<UserMissionEntry>,
    errors: &mut Vec<String>,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !entry.file_type().map(|kind| kind.is_file()).unwrap_or(false) {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let Some((_, extension)) = file_name.rsplit_once('.') else {
            continue;
        };
        if !extension.eq_ignore_ascii_case("mrf") && !extension.eq_ignore_ascii_case("pff") {
            continue;
        }
        if exclude_stock && stock_archive_name(&file_name) {
            continue;
        }
        let label = display_library_path(game_dir, &path);
        match archive_mission_stems(&path) {
            Ok(stems) => {
                for stem in stems {
                    entries.push(UserMissionEntry {
                        stem,
                        source_label: label.clone(),
                        source: UserMissionSource::Archive(path.clone()),
                    });
                }
            }
            Err(error) => errors.push(format!("{label}: {error}")),
        }
    }
}

fn scan_loose_dir(
    game_dir: &Path,
    dir: &Path,
    entries: &mut Vec<UserMissionEntry>,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    let mut stems = BTreeSet::new();
    for entry in read_dir.flatten() {
        if !entry.file_type().map(|kind| kind.is_file()).unwrap_or(false) {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if let Some(stem) = mission_stem_from_name(&file_name) {
            stems.insert(stem);
        }
    }
    if stems.is_empty() {
        return;
    }
    let label = display_library_path(game_dir, dir);
    for stem in stems {
        entries.push(UserMissionEntry {
            stem,
            source_label: label.clone(),
            source: UserMissionSource::LooseDir(dir.to_path_buf()),
        });
    }
}

/// Discover the frontend user-mission library. The game directory itself is
/// scanned for retail `.MRF` archives because the oracle dialog opened in
/// the install directory; `<game>/missions` is the host library for both
/// archives and loose mission folders. Scanning is deliberately shallow -
/// direct files plus one folder level - so dropping a wholesale extracted
/// asset tree into the library cannot turn discovery into a recursive crawl.
pub(crate) fn discover_user_missions(game_dir: &Path) -> UserMissionDiscovery {
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    scan_archive_dir(game_dir, game_dir, true, &mut entries, &mut errors);
    let library = game_dir.join("missions");
    scan_archive_dir(game_dir, &library, false, &mut entries, &mut errors);
    scan_loose_dir(game_dir, &library, &mut entries);
    if let Ok(read_dir) = fs::read_dir(&library) {
        for child in read_dir.flatten() {
            let child_path = child.path();
            if !child.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                continue;
            }
            scan_archive_dir(game_dir, &child_path, false, &mut entries, &mut errors);
            scan_loose_dir(game_dir, &child_path, &mut entries);
        }
    }

    let mut seen = BTreeSet::new();
    entries.retain(|entry| {
        let source_path = match &entry.source {
            UserMissionSource::Archive(path) | UserMissionSource::LooseDir(path) => path,
        };
        seen.insert((
            entry.stem.clone(),
            source_path.to_string_lossy().to_ascii_lowercase(),
        ))
    });
    entries.sort_by(|first, second| {
        first
            .stem
            .cmp(&second.stem)
            .then_with(|| first.source_label.cmp(&second.source_label))
    });
    errors.sort();
    errors.dedup();
    UserMissionDiscovery { entries, errors }
}

fn user_menu_text(text: &str, limit: usize) -> String {
    let mut clean = mp_text(text);
    if clean.chars().count() > limit {
        clean = clean.chars().take(limit.saturating_sub(3)).collect();
        clean.push_str("...");
    }
    clean
}

fn user_mission_entry_token(index: usize) -> String {
    format!("UM{index:06}")
}

fn parse_user_mission_entry_token(token: &str) -> Option<usize> {
    let digits = token.strip_prefix("UM")?;
    if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn user_page_count(entry_count: usize) -> usize {
    ((entry_count.max(1) + USER_MENU_ROWS_PER_PAGE - 1) / USER_MENU_ROWS_PER_PAGE).max(1)
}

impl GameApp {
    fn user_menu_script(&self) -> String {
        let page_count = user_page_count(self.user_missions.len());
        let page = self.user_mission_page.min(page_count - 1);
        let start = page * USER_MENU_ROWS_PER_PAGE;
        let end = (start + USER_MENU_ROWS_PER_PAGE).min(self.user_missions.len());
        let mut lines = vec![
            format!(">{USER_MENU_RECORD}<"),
            "|.|1|oUser Missions".to_string(),
            "|<|-".to_string(),
        ];
        if self.user_missions.is_empty() {
            lines.push("  |d(no user missions found)".to_string());
        }
        for index in start..end {
            let entry = &self.user_missions[index];
            let stem = user_menu_text(&entry.stem, 24);
            let source = user_menu_text(&entry.source_label, 42);
            lines.push(format!(
                "  |g{stem}  |d{source}~{}",
                user_mission_entry_token(index)
            ));
        }
        lines.push("|-".to_string());
        if page > 0 {
            lines.push("  |gPrevious Page~UPRV".to_string());
        }
        if page + 1 < page_count {
            lines.push("  |gNext Page~UNXT".to_string());
        }
        lines.push("  |gRefresh~URFSH".to_string());
        lines.push("  |wBack~UBACK".to_string());
        lines.push("|.|0|rPlace .MRF/.PFF archives or mission folders in missions/".to_string());
        if let Some(error) = self.user_mission_scan_errors.first() {
            lines.push(format!("|.|0|r{}", user_menu_text(error, 76)));
        }
        lines.push("<".to_string());
        lines.join("\n")
    }

    fn install_user_menu_record(&mut self) {
        let script = self.user_menu_script();
        let Some(tables) = self.mnu.as_mut() else {
            return;
        };
        tables.records.retain(|record| record.name != USER_MENU_RECORD);
        let mut generated = fontmgr::MnuTables::parse(&script);
        if let Some(record) = generated.records.pop() {
            tables.records.push(record);
        }
    }

    fn refresh_user_missions(&mut self, keep_page: bool) {
        let page = if keep_page { self.user_mission_page } else { 0 };
        let discovery = discover_user_missions(&self.game_dir);
        self.user_missions = discovery.entries;
        self.user_mission_scan_errors = discovery.errors;
        self.user_mission_page = page.min(user_page_count(self.user_missions.len()) - 1);
        self.install_user_menu_record();
    }

    /// Host presentation of the oracle `~USER` library picker. The oracle
    /// opened a Win32 `GetOpenFileNameA` dialog filtered to `*.MRF`; this
    /// browser keeps the player inside the retail script-menu flow and feeds
    /// generated rows through the same FONTMGR renderer.
    pub(crate) fn enter_user_missions(&mut self) {
        if self.mnu.is_none() {
            self.notice = Some("USER MISSION MENU REQUIRES WC3.MNU".to_string());
            return;
        }
        self.refresh_user_missions(false);
        self.enter_script_record(USER_MENU_RECORD);
    }

    fn set_user_mission_page(&mut self, page: usize) {
        self.user_mission_page = page.min(user_page_count(self.user_missions.len()) - 1);
        self.install_user_menu_record();
        self.selected = 0;
        self.notice = None;
    }

    fn activate_user_mission_entry(&mut self, index: usize, action_token: &str) {
        let Some(entry) = self.user_missions.get(index).cloned() else {
            self.notice = Some("USER MISSION NO LONGER AVAILABLE - REFRESH".to_string());
            return;
        };
        let mount_result = match &entry.source {
            UserMissionSource::Archive(path) => self.assets.replace_user_pff_override(path),
            UserMissionSource::LooseDir(dir) => {
                self.assets.replace_user_loose_override(dir.clone());
                Ok(())
            }
        };
        if let Err(error) = mount_result {
            self.notice = Some(format!(
                "CANNOT OPEN {}: {}",
                user_menu_text(&entry.source_label, 36),
                error
            ));
            return;
        }
        let mission_file = format!("{}.MIS", entry.stem);
        if !self.assets.user_override_exists(&mission_file) {
            self.notice = Some(format!("{mission_file} NOT FOUND IN USER MISSION"));
            return;
        }
        self.mission_token = entry.stem;
        self.user_mission_action = Some(action_token.to_string());
        self.enter_preflight(Some(USER_MENU_RECORD.to_string()));
    }

    /// Dispatch generated `>USER` rows. Entry tokens carry the discovery
    /// index (`UM000000`); control tokens are short names because FONTMGR
    /// truncates activations to eight alphanumeric characters.
    pub(crate) fn activate_user_menu_token(&mut self, token: &str) -> bool {
        let upper = token.to_ascii_uppercase();
        if let Some(index) = parse_user_mission_entry_token(&upper) {
            self.activate_user_mission_entry(index, &upper);
            return true;
        }
        match upper.as_str() {
            "UBACK" => self.script_back(),
            "URFSH" => {
                self.refresh_user_missions(true);
                self.selected = 0;
                self.notice = None;
            }
            "UPRV" => {
                let page = self.user_mission_page.saturating_sub(1);
                self.set_user_mission_page(page);
            }
            "UNXT" => {
                let page = (self.user_mission_page + 1).min(user_page_count(self.user_missions.len()) - 1);
                self.set_user_mission_page(page);
            }
            _ => return false,
        }
        true
    }
}
