use crate::cli_config::{
    cli_net_impairment, configured_file_resolution, configured_renderer, cycle_resolution_option, mission_resolution,
    retail_video_class, RETAIL_VIDEO_CLASS_INDEX,
};
use crate::draw2d::{draw_centered, draw_text, fill_rect};
use crate::frontend_visuals::{self, Rect};
use crate::mission_end::{MissionEndCommand, MissionEndKind};
use crate::mission_objects::{render_distance_level_label, RENDER_DISTANCE_LEVEL_COUNT};
use crate::mission_session::{gamma_scaled_palette, MissionHostRequest, MissionSession};
use crate::mission_setup::{install_mission_audio, load_inf, load_preflight};
use crate::preflight_screens::{
    build_menu_palette, MapArt, MenuChrome, PreflightFlow, PreflightOutcome,
};
use crate::{audio, bar0, cinematic, config_store, fontmgr, input, savefiles};
use cg_asset::{AssetSource, FntFont, Vfs};
use cg_core::menu_text_input::{
    commit_pilot_line_editor, LineEditorInput, LineEditorState, PilotNameLineEditor,
};
use cg_core::savegame::{
    campaign_grid_update, mission_grid_position, mission_score, service_record_for_pilot,
    CareerImage, GRID_BEATEN, GRID_COLS, GRID_LEN, GRID_LOCKED, PILOT_SLOTS, STRING_FILL,
};
use cg_core::{
    FlightModel, FlightTuning, Keybinds, MENU_ACCEPT, MENU_BACK, MENU_DOWN, MENU_LEFT, MENU_RIGHT,
    MENU_UP,
};
use cg_shell::{FrameSource, InputState, Key};
use rodio::Source as _;
use std::path::PathBuf;

mod capture;
mod credits;
mod frame_source;
#[cfg(test)]
mod tests;
mod host_config;
mod multiplayer;
mod options;
mod preflight;
mod script_menu;
mod services;
mod user_missions;

pub use capture::{capture_menu_frame, dump_frontend_corpus, menu};

#[derive(Debug, Clone, PartialEq, Eq)]
enum MenuScreen {
    Main,
    PilotRoster,
    DutyRoster,
    Training,
    Preflight,
    /// Host Options screen: the safe subset of the in-flight escape-menu
    /// settings (sound/music, video, flight assists, control inversions,
    /// keybinds) plus the `[enhancements]` toggles. Reached from the retail
    /// MAIN record's injected `OPTS` row and from the prototype Main screen.
    Options,
    /// Capture-next-key editor for the complete bindable-action table.
    HostKeybinds,
    /// Multiplayer screen for the cg-server/TCP lane: server connect,
    /// lobby browser, and the joined-lobby ready room.
    Multiplayer,
    /// A retail WC3.MNU record being interpreted by FONTMGR. The record
    /// name is the oracle dispatcher/menu name (`NAME`, `MAIN`, `MIS1`…).
    Script(String),
    /// Retail CREDITS.TXT roll over CREDITS.PCX, entered by the `~CRED`
    /// dispatcher action and exited back to its invoking script record.
    Credits,
}

/// Options hub pages. The screen splits its settings into one page per
/// section - every page is short enough to render whole, so no scroll
/// window exists to glitch at the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionsPage {
    Hub,
    SoundMusic,
    Video,
    ViewCycle,
    Flight,
    Controls,
    Enhancements,
    /// Group picker for the `[tuning]` gameplay profiles.
    Tuning,
    /// One group's tuning editor; the payload selects Player/Allies/Enemies.
    TuningGroup(cg_core::sim::TuningSide),
}

/// One selectable row on an Options page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionsEntry {
    /// Cyclic value row - `adjust_options_row` owns the edit.
    Adjust(usize),
    /// Opens another Options page.
    Page(OptionsPage),
    /// One camera mode row in the ordered view-cycle editor.
    ViewCycleMode(usize),
    /// Opens the keybind editor with Options as its return screen.
    KeyBinds,
    /// Sub-page: back to the hub. Hub: leave Options entirely.
    Back,
}

/// Fixed-width pilot-name edit in progress. The oracle's
/// `menu_text_input_edit` operates inline on the active record - roster
/// names (12 bytes) are the one fixed-width lane this port still edits;
/// the modem phonebook and chat-macro lanes belonged to the unimplemented
/// retail transports.
struct MenuTextEditor {
    slot: usize,
    editor: PilotNameLineEditor,
}

impl MenuTextEditor {
    fn pilot(slot: usize, career: &CareerImage) -> Self {
        Self {
            slot,
            editor: PilotNameLineEditor::new(&career.pilot_names[slot]),
        }
    }

    fn handle_input(&mut self, input: LineEditorInput) -> LineEditorState {
        self.editor.handle_input(input)
    }

    /// Live fixed-width text substituted into the record line currently
    /// being edited. Inactive fill cells remain spaces so the cursor cell is
    /// visible even when the oracle editor has blanked the field on entry.
    fn replacement_for(&self, record_name: &str, slot: usize) -> Option<String> {
        if record_name != "NAME" || self.slot != slot {
            return None;
        }
        let cursor = self.editor.cursor();
        Some(
            self.editor
                .bytes()
                .iter()
                .enumerate()
                .map(|(index, byte)| {
                    if index == cursor {
                        '_'
                    } else if *byte == STRING_FILL {
                        ' '
                    } else {
                        *byte as char
                    }
                })
                .collect(),
        )
    }

    /// Commit an accepted editor into its exact fixed-width career-image
    /// lane. Cancelled and unfinished edits return false and leave the image
    /// untouched, matching the oracle modal's ESC-restore behavior.
    fn commit(self, career: &mut CareerImage) -> bool {
        commit_pilot_line_editor(career, self.slot, &self.editor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SoundbankMenuCandidate {
    path: PathBuf,
    value: String,
    label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionsTextEditKind {
    Soundbank,
    ZoomPresets,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct OptionsTextEdit {
    kind: OptionsTextEditKind,
    text: String,
    cursor: usize,
}

impl OptionsTextEdit {
    fn new(kind: OptionsTextEditKind, text: String) -> Self {
        let cursor = text.len();
        Self { kind, text, cursor }
    }

    fn move_left(&mut self) {
        self.cursor = self.text[..self.cursor]
            .chars()
            .last()
            .map(|ch| self.cursor - ch.len_utf8())
            .unwrap_or(0);
    }

    fn move_right(&mut self) {
        if let Some(ch) = self.text[self.cursor..].chars().next() {
            self.cursor += ch.len_utf8();
        }
    }

    fn insert(&mut self, ch: char) {
        if ch.is_ascii() && !ch.is_ascii_control() && self.text.len() < 240 {
            self.text.insert(self.cursor, ch);
            self.cursor += ch.len_utf8();
        }
    }

    fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = self.text[..self.cursor]
            .chars()
            .last()
            .map(|ch| self.cursor - ch.len_utf8())
            .unwrap_or(0);
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    fn delete(&mut self) {
        if let Some(ch) = self.text[self.cursor..].chars().next() {
            self.text.replace_range(self.cursor..self.cursor + ch.len_utf8(), "");
        }
    }

    fn display(&self, width: usize) -> String {
        let mut chars: Vec<char> = self.text.chars().collect();
        let cursor = self.text[..self.cursor].chars().count();
        chars.insert(cursor, '_');
        let start = cursor.saturating_sub(width.saturating_sub(1));
        let end = (start + width).min(chars.len());
        chars[start..end].iter().collect()
    }
}

/// Multiplayer wizard stage: server entry → auto-fetched lobby list → join.
/// The lobby id is an implementation detail carried in `lobby_id`; the
/// player only ever selects a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MpStage {
    Server,
    List,
}

/// One worker-backed lobby-list request plus the exact server string it
/// belongs to, so editing the server supersedes rather than starves behind
/// an older unreachable request.
struct MpListJob {
    server: String,
    rx: std::sync::mpsc::Receiver<(String, Result<Vec<crate::net_client::LobbySummary>, String>)>,
}

/// Frontend multiplayer join/lobby state. `client` is `Some` once JOIN
/// succeeded and the lobby phase begins; the roster mirrors the server's
/// LOBBY_STATE snapshots for display.
struct MpJoin {
    server: String,
    name: String,
    /// Menu row currently being line-edited (`0` for the server field,
    /// `3` for the joined-lobby player name); `None` means plain row
    /// navigation.
    editing: Option<usize>,
    client: Option<crate::net_client::NetClient>,
    ready: bool,
    roster: Vec<crate::net_client::RosterEntry>,
    status: String,
    /// Browse state for the List stage; `mp_selected` indexes the lobby
    /// rows plus REFRESH/BACK, `list_top` is the scroll window origin.
    lobbies: Vec<crate::net_client::LobbySummary>,
    list_top: usize,
    /// Server-assigned id of the lobby picked in the List stage.
    lobby_id: u32,
    stage: MpStage,
    /// Effective lobby gameplay tuning profile mirrored from
    /// `LOBBY_STATE.gameplay_tuning` / `JoinAccept.modifiers.tuning` for
    /// the waiting-lobby display. `None` is stock; display only - the
    /// authoritative copy arrives locked into START.
    tuning: Option<cg_core::sim::GameplayTuning>,
    /// Respawn/death ruleset mirrored from JOIN_ACCEPT and live
    /// LOBBY_STATE snapshots. Display only - START carries the
    /// authoritative locked copy in its modifiers.
    death_policy: String,
    /// Last verified mission-bundle generation extracted into the VFS.
    /// Admin mission swaps increment the client's generation after hash
    /// verification; only then may the download cache replace the mount.
    installed_mission_version: u64,
    /// In-flight lobby-browser request, keyed by the exact server string so
    /// a late answer cannot overwrite a newer server edit.
    list_job: Option<MpListJob>,
    /// In-flight lobby join, keyed by server and lobby id. The worker owns
    /// the blocking connect/mission-transfer path; the menu thread only
    /// consumes its completed result.
    join_job: Option<
        std::sync::mpsc::Receiver<(String, u32, Result<crate::net_client::NetClient, String>)>,
    >,
}

/// One interpreted script line plus its ordinal among selectable items.
struct ScriptLineView {
    expanded: fontmgr::ExpandedLine,
    action: Option<fontmgr::MenuAction>,
    item_index: Option<usize>,
    /// Font bank active at the start of this line. FONTMGR font selection is
    /// persistent across lines, unlike the prototype's line-local default.
    initial_font_digit: u8,
    /// Persistent oracle justification mode used to position this line.
    justification: u8,
}

/// Shipping FONTMGR bank order documented in the HUD geometry spec:
/// HELV8/12/24, HUD5, then HUD8/12/16/24/32.
pub(crate) struct MenuFonts {
    fonts: [Option<FntFont>; 9],
}

impl MenuFonts {
    pub(crate) fn load(assets: &mut Vfs) -> Self {
        const NAMES: [&str; 9] = [
            "HELV8.FNT",
            "HELV12.FNT",
            "HELV24.FNT",
            "HUD5.FNT",
            "HUD8.FNT",
            "HUD12.FNT",
            "HUD16.FNT",
            "HUD24.FNT",
            "HUD32.FNT",
        ];
        let mut fonts = [None, None, None, None, None, None, None, None, None];
        for (slot, name) in fonts.iter_mut().zip(NAMES) {
            *slot = assets
                .extract(name)
                .ok()
                .flatten()
                .and_then(|bytes| cg_asset::parse_fnt(&bytes).ok());
        }
        MenuFonts { fonts }
    }

    /// Bank lookup with the oracle font-resolution class offset. The
    /// frontend runs the menus video mode at 640×480, where the oracle
    /// font table resolves one bank higher than the 320×200 class -
    /// captured NAME frames show `|1` lines rendered with HELV24 metrics
    /// and the `|0` footer with HELV12.
    pub(crate) fn bank_shifted(&self, digit: u8, shift: u8) -> Option<&FntFont> {
        self.bank_index(digit as usize + shift as usize)
    }

    pub(crate) fn bank_index(&self, index: usize) -> Option<&FntFont> {
        self.fonts
            .get(index)
            .and_then(Option::as_ref)
            .or(self.fonts[0].as_ref())
            .or(self.fonts[4].as_ref())
            .or_else(|| self.fonts.iter().flatten().next())
    }
}

/// One decoded indexed image plus its palette-importance weights when the
/// container carries them. The oracle's palette-usage counters are the
/// LZP1 `CerP` weights verbatim - they record scaled draw counts rather
/// than the decode-time pixel histogram - so negotiation must see them.
struct IndexedArtwork {
    image: cg_asset::pcx::PcxImage,
    palette_weights: Option<Box<[u32; 256]>>,
}

/// Decode either indexed-image container used by the retail art stack. Most
/// frontend/mission artwork is LZP1-compressed rather than raw PCX; treating
/// the archive bytes as raw PCX was the reason the menu backdrop silently
/// disappeared behind the script text.
fn decode_indexed_artwork(bytes: &[u8]) -> Result<IndexedArtwork, String> {
    if bytes.starts_with(b"LZP1") {
        let image = cg_asset::lzp1::decode(bytes).map_err(|error| error.to_string())?;
        Ok(IndexedArtwork {
            image: cg_asset::pcx::PcxImage {
                width: image.width,
                height: image.height,
                pixels: image.pixels,
                palette: Some(image.palette),
                rle_consumed: 0,
            },
            palette_weights: image.palette_weights,
        })
    } else {
        Ok(IndexedArtwork {
            image: cg_asset::pcx::decode(bytes).map_err(|error| error.to_string())?,
            palette_weights: None,
        })
    }
}

/// One image's palette-usage registration: the masked (&0xfe) source
/// palette, the per-index `CerP` importance weights (or a decode-time
/// pixel histogram for raw PCX), and the local-index → committed-index
/// remap the negotiation fills in.
struct ImagePaletteUsage {
    /// Asset name, kept so draw paths can find this image's remap table.
    name: String,
    /// Source palette rounded down to even - the seven-bit values the
    /// oracle palette-load path produces.
    masked: [[u8; 3]; 256],
    /// Per-index usage weights; the oracle populates only nonzero entries,
    /// in index order.
    weights: [u32; 256],
    /// Masked palette[18] of this image. The oracle's seeded scheme table
    /// keeps this leftover triple in usage slot 18 when the next screen
    /// family negotiates, so each family passes it forward.
    carry: [u8; 3],
    /// Local palette index → committed palette index, rebuilt by
    /// `negotiate_menu_palette` the way FUN_0041983c rebuilds the oracle
    /// remap tables. Index zero always maps to the transparency key.
    remap: [u8; 256],
}

fn image_palette_usage(name: &str, art: &IndexedArtwork) -> ImagePaletteUsage {
    let mut usage = ImagePaletteUsage {
        name: name.to_string(),
        masked: [[0u8; 3]; 256],
        weights: [0u32; 256],
        carry: [0, 0, 0],
        remap: [0u8; 256],
    };
    if let Some(palette) = art.image.palette.as_ref() {
        for (index, entry) in palette.iter().enumerate() {
            usage.masked[index] = [entry[0] & 254, entry[1] & 254, entry[2] & 254];
        }
        usage.carry = usage.masked[18];
    }
    if let Some(weights) = art.palette_weights.as_ref() {
        usage.weights = **weights;
    } else {
        for &pixel in &art.image.pixels {
            usage.weights[pixel as usize] += 1;
        }
    }
    usage
}

/// FUN_00417740/FUN_00417860 color distance: per-channel squared LUTs
/// applied in halved RGB space with the 30/45/25 channel weights.
fn palette_usage_distance(first: [u8; 3], second: [u8; 3]) -> i64 {
    let delta_r = (i64::from(first[0]) - i64::from(second[0])) >> 1;
    let delta_g = (i64::from(first[1]) - i64::from(second[1])) >> 1;
    let delta_b = (i64::from(first[2]) - i64::from(second[2])) >> 1;
    (30 * delta_r) * (30 * delta_r)
        + (45 * delta_g) * (45 * delta_g)
        + (25 * delta_b) * (25 * delta_b)
}

/// FUN_00415195 weight shift used by the menu registration path.
const PALETTE_WEIGHT_SHIFT: u32 = 1;
/// DAT_00418810: nearest-match distance gate for merging a registered
/// color into an existing usage slot.
const PALETTE_MATCH_LIMIT: i64 = 2_500;

/// FUN_00418608 palette-cache populate: each nonzero-weight source entry
/// merges its shifted weight into the nearest existing usage slot when the
/// halved-RGB distance stays within the gate, otherwise appends a new
/// slot. The merge only steers the committed weights - the oracle rebuilds
/// each image's remap as a pure nearest-match pass (palette_remap_table_
/// build 004142e0), so no per-source slot assignment is recorded.
fn palette_usage_populate(
    rgb: &mut Vec<[u8; 3]>,
    weight: &mut Vec<u32>,
    count: &mut usize,
    source_rgb: &[[u8; 3]; 256],
    source_weight: &[u32; 256],
) {
    for index in 1..256usize {
        let raw_weight = source_weight[index];
        if raw_weight == 0 {
            continue;
        }
        let slot_weight = raw_weight >> PALETTE_WEIGHT_SHIFT;
        let query = source_rgb[index];
        let mut merged = false;
        if *count != 0 {
            let mut best_distance = i64::MAX;
            let mut best_index = 0usize;
            for slot_index in 1..=*count {
                let distance = palette_usage_distance(rgb[slot_index], query);
                if distance < best_distance {
                    best_distance = distance;
                    best_index = slot_index;
                }
                if distance == 0 {
                    break;
                }
            }
            if best_distance <= PALETTE_MATCH_LIMIT {
                weight[best_index] = weight[best_index].wrapping_add(slot_weight);
                merged = true;
            }
        }
        if !merged {
            *count += 1;
            rgb.push(query);
            weight.push(slot_weight);
        }
    }
}

/// FUN_0041b440: Knuth shellsort (gap = gap*3+1 grown above count, then
/// gap /= 3) ordering the usage table by descending weight while carrying
/// the RGB triples and each slot's identity. Entries whose weight retains
/// bit 31 are sentinel-protected and never move, which pins the
/// heavyweight scheme slot and the index-zero barrier in place.
fn palette_usage_shellsort(rgb: &mut [[u8; 3]], weight: &mut [u32], ids: &mut [u16], count: usize) {
    let mut gap = 0usize;
    loop {
        gap = gap * 3 + 1;
        if gap >= count {
            break;
        }
    }
    loop {
        gap /= 3;
        let mut slot_index = gap;
        loop {
            let entry_weight = weight[slot_index];
            let entry_color = rgb[slot_index];
            let entry_id = ids[slot_index];
            let mut insert_index = slot_index;
            if entry_weight & (1 << 31) == 0 {
                loop {
                    let compare_index = insert_index - gap;
                    if entry_weight <= weight[compare_index]
                        || weight[compare_index] & (1 << 31) != 0
                    {
                        break;
                    }
                    weight[insert_index] = weight[compare_index];
                    rgb[insert_index] = rgb[compare_index];
                    ids[insert_index] = ids[compare_index];
                    insert_index = compare_index;
                    if insert_index < gap {
                        break;
                    }
                }
                rgb[insert_index] = entry_color;
                weight[insert_index] = entry_weight;
                ids[insert_index] = entry_id;
            }
            slot_index += 1;
            if slot_index >= count {
                break;
            }
        }
        if gap < 2 {
            return;
        }
    }
}

/// Negotiate the frontend working palette the way the oracle PALMGR does
/// for menu screens. The usage table opens with the index-zero black
/// barrier at sentinel weight 0xf0000000, then FUN_00417e4e seeds the
/// eighteen scheme slots - the heavyweight lands on the alternate scheme's
/// second triple because the source table's index zero (white) never
/// enters the usage array; the committed palette's slot 255 is forced to
/// white instead. Scheme slot 18 carries `stale`, the masked palette[18]
/// leftover from the previously registered image. Each image then
/// contributes its weighted colors in registration order, the table is
/// shellsorted by descending weight, and the top 254 entries commit.
/// Returns the committed palette plus the oracle match table, which
/// drives every registered image's `remap` rebuild exactly like
/// palette_remap_table_build 004142e0: each source palette index
/// nearest-matches into the committed palette.
fn negotiate_menu_palette(
    usages: &mut [ImagePaletteUsage],
    stale: [u8; 3],
) -> ([[u8; 3]; 256], frontend_visuals::MenuPaletteMatcher) {
    let mut rgb = vec![[0u8; 3]];
    let mut weight = vec![4_026_531_840u32];
    let mut count = 0usize;
    // FUN_00417e4e scheme seed: eighteen populate entries at indices
    // 1..=18 - the heavyweight on the scheme's second triple, the rest at
    // 0x2000000, and slot 18 holding the stale leftover.
    let mut seed_rgb = [[0u8; 3]; 256];
    let mut seed_weight = [0u32; 256];
    seed_rgb[1] = frontend_visuals::MENU_SCHEME_ALT_RGB[1];
    seed_weight[1] = 4_026_531_840;
    for (offset, &scheme_rgb) in frontend_visuals::MENU_SCHEME_ALT_RGB[2..]
        .iter()
        .enumerate()
    {
        seed_rgb[2 + offset] = scheme_rgb;
        seed_weight[2 + offset] = 33_554_432;
    }
    seed_rgb[18] = stale;
    seed_weight[18] = 33_554_432;
    palette_usage_populate(&mut rgb, &mut weight, &mut count, &seed_rgb, &seed_weight);
    for usage in usages.iter() {
        palette_usage_populate(
            &mut rgb,
            &mut weight,
            &mut count,
            &usage.masked,
            &usage.weights,
        );
    }
    // The FUN_00419a05 merge pass only runs when the usage table outgrows
    // the 0x1a9 "Magic Pal Number"; every captured menu family stays under
    // it (416 entries maximum), so the table sorts and commits directly.
    let mut ids: Vec<u16> = (0..rgb.len() as u16).collect();
    palette_usage_shellsort(&mut rgb, &mut weight, &mut ids, count);
    let mut palette = [[0u8; 3]; 256];
    for (index, slot) in palette.iter_mut().enumerate().take(255) {
        if let Some(&color) = rgb.get(index) {
            *slot = color;
        }
    }
    palette[255] = [255, 255, 255];
    // The match table's fixup duplicates entry 254 into position 255, so
    // the forced white never enters the candidate table - it can be built
    // straight over the committed palette.
    let matcher = frontend_visuals::MenuPaletteMatcher::new(&palette);
    // palette_remap_table_build 004142e0: every source index nearest-
    // matches into the committed palette through the match table; index
    // zero stays the transparency key.
    for usage in usages.iter_mut() {
        for index in 1..256usize {
            usage.remap[index] = matcher.nearest(usage.masked[index]);
        }
    }
    (palette, matcher)
}

/// One decoded image already remapped into a `MenuVisuals` palette index
/// space; palette index zero remains the oracle transparency key.
#[derive(Clone)]
struct ScriptSprite {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// Native 640×480 script-menu artwork sources. The oracle transition
/// loader places the panel sprite over the full-frame backdrop inside the
/// smoked-glass frame region, so the composite cannot be baked at load
/// time - the destination rectangle depends on each record's measured
/// frame. Both sprites are stored remapped; the blend table drives the
/// oracle filtered scaler for the panel.
struct ScriptArtwork {
    backdrop: Option<ScriptSprite>,
    panel: Option<ScriptSprite>,
    blend: Vec<u8>,
}

/// One frontend screen family's negotiated palette plus everything resolved
/// against it: the composited screen artwork (already in palette index
/// space), the frame/highlight chrome, and the text shade ramps. The oracle
/// renegotiates DAT_004d0ad0 per screen; keeping the bundle together keeps
/// artwork remap, chrome colors, and ramp indices in one index space.
struct MenuVisuals {
    artwork: Option<frontend_visuals::ScreenArtwork>,
    script_art: Option<ScriptArtwork>,
    palette: [[u8; 3]; 256],
    chrome: MenuChrome,
    text_ramps: [[u8; 24]; 9],
    /// Registered image usages in oracle registration order, retained so a
    /// later image (the preflight overview map) can join the negotiation.
    palette_usages: Vec<ImagePaletteUsage>,
    /// Seeded usage-slot-18 leftover: the masked palette[18] of the
    /// previous screen family's last registered image.
    seed_stale: [u8; 3],
}

/// Remap one decoded image into the negotiated palette index space through
/// its negotiation-rebuilt remap table, preserving index zero as the
/// transparency key.
fn remap_script_sprite(image: &cg_asset::pcx::PcxImage, table: &[u8; 256]) -> ScriptSprite {
    let pixels = if image.palette.is_some() {
        cg_render::remap_pixels(&image.pixels, table)
    } else {
        image.pixels.clone()
    };
    ScriptSprite {
        width: image.width,
        height: image.height,
        pixels,
    }
}

impl MenuVisuals {
    fn assemble(
        palette_usages: Vec<ImagePaletteUsage>,
        seed_stale: [u8; 3],
        artwork: Option<frontend_visuals::ScreenArtwork>,
        script_art: Option<ScriptArtwork>,
        palette: [[u8; 3]; 256],
        matcher: &frontend_visuals::MenuPaletteMatcher,
    ) -> Self {
        let chrome = MenuChrome::new(&palette, matcher);
        let text_ramps = menu_text_ramps(matcher);
        Self {
            artwork,
            script_art,
            palette,
            chrome,
            text_ramps,
            palette_usages,
            seed_stale,
        }
    }

    /// Masked palette[18] of the last registered image - the leftover the
    /// oracle seeds into the next screen family's usage slot 18.
    fn palette_carry(&self) -> [u8; 3] {
        self.palette_usages
            .last()
            .map(|usage| usage.carry)
            .unwrap_or([0, 0, 0])
    }

    /// Fixed-palette bundle for the prototype fallback screens, preserving
    /// the hand-authored palette those hardcoded color indices were drawn for.
    fn fixed(artwork: Option<frontend_visuals::ScreenArtwork>) -> Self {
        let palette = *build_menu_palette();
        let matcher = frontend_visuals::MenuPaletteMatcher::new(&palette);
        Self::assemble(Vec::new(), [0, 0, 0], artwork, None, palette, &matcher)
    }

    /// Register another image ahead of the existing usages and rebuild
    /// every palette-derived table. The oracle's preflight negotiation
    /// registers the per-mission overview map first - it is already loaded
    /// when the screen family's usage table is seeded - so late-arriving
    /// mission artwork prepends rather than appends. Re-entering preflight
    /// re-registers the same mission's map once, not additively.
    fn prepend_palette_source(&mut self, usage: ImagePaletteUsage) {
        self.palette_usages.retain(|u| u.name != usage.name);
        self.palette_usages.insert(0, usage);
        let (palette, matcher) = negotiate_menu_palette(&mut self.palette_usages, self.seed_stale);
        self.palette = palette;
        self.chrome = MenuChrome::new(&palette, &matcher);
        self.text_ramps = menu_text_ramps(&matcher);
    }
}

/// Script-menu visuals: PANEL_OB badge panel over the screen family's
/// background, negotiated into a palette weighted by both images' usage.
/// The oracle picks the backdrop per menu record - the NAME roster captures
/// show COM_BK01 while the duty/training menus show the CMOFLUFF pair - so
/// each family negotiates its own palette instead of sharing one cube.
fn load_script_visuals(assets: &mut Vfs, background_names: &[&str], stale: [u8; 3]) -> MenuVisuals {
    let panel = assets
        .extract(&frontend_visuals::default_panel_filename())
        .ok()
        .flatten()
        .and_then(|bytes| decode_indexed_artwork(&bytes).ok());
    let background = background_names.iter().find_map(|name| {
        assets
            .extract(name)
            .ok()
            .flatten()
            .and_then(|bytes| decode_indexed_artwork(&bytes).ok())
            .map(|art| (*name, art))
    });
    // Oracle registration order for script menus is panel first, then the
    // screen-family backdrop - captured palettes only reproduce when the
    // PANEL_OB usage lands ahead of the background's.
    let panel_name = frontend_visuals::default_panel_filename();
    let mut usages = Vec::new();
    if let Some(panel) = panel.as_ref() {
        usages.push(image_palette_usage(&panel_name, panel));
    }
    if let Some((name, background)) = background.as_ref() {
        usages.push(image_palette_usage(name, background));
    }
    // The palette is negotiated before compositing so the artwork remap and
    // the reported framebuffer palette share one index space. Script menus
    // render at the oracle's native 640×480: the backdrop fills the frame
    // and the panel sprite is placed per-record inside the smoked frame
    // rect, so the sprites stay uncomposited until draw time.
    let (palette, matcher) = negotiate_menu_palette(&mut usages, stale);
    let script_art = match (panel.as_ref(), background.as_ref()) {
        (Some(panel), Some((_, background))) => Some(ScriptArtwork {
            backdrop: Some(remap_script_sprite(&background.image, &usages[1].remap)),
            panel: Some(remap_script_sprite(&panel.image, &usages[0].remap)),
            blend: cg_render::build_palette_blend_table(&palette),
        }),
        _ => None,
    };
    MenuVisuals::assemble(usages, stale, None, script_art, palette, &matcher)
}

/// Preflight visuals: the briefing/map/loadout screens share one negotiated
/// palette in the oracle captures. CC_SCRN5 supplies the cockpit backdrop,
/// BUTTNS the shared button art, and COM3_LDN the loadout art; the
/// per-mission overview map is registered ahead of all three when
/// `enter_preflight` decodes it.
fn load_preflight_visuals(assets: &mut Vfs, stale: [u8; 3]) -> MenuVisuals {
    let mut usages = Vec::new();
    for name in ["CC_SCRN5.PCX", "BUTTNS.PCX", "COM3_LDN.PCX"] {
        if let Ok(Some(bytes)) = assets.extract(name) {
            if let Ok(art) = decode_indexed_artwork(&bytes) {
                usages.push(image_palette_usage(name, &art));
            }
        }
    }
    let (palette, matcher) = negotiate_menu_palette(&mut usages, stale);
    MenuVisuals::assemble(usages, stale, None, None, palette, &matcher)
}

pub(crate) fn menu_text_ramps(matcher: &frontend_visuals::MenuPaletteMatcher) -> [[u8; 24]; 9] {
    // standard_color_ramps_build 0041b86b builds seven contiguous 24-byte
    // records (w, r, g, b, y, o, l at DAT_0041b7c0) from the bright member
    // of each scheme pair - DAT_004181c6 is the scheme array itself,
    // which menu_colors_load_alt 004122ad overwrites with the alternate
    // scheme - blended toward the (00,21,35) tint the builder reads out
    // of its own code bytes at 0041b868. The FONTMGR letter dispatch at
    // 00412a70 maps 'x' to record g+8 and 'd' to record l+4 - overlapping
    // windows into the same blob, not separately built ramps - so 'x'
    // text draws the dark green range and 'd' text the mid-gray range.
    let ramp = |base: [u8; 3]| {
        frontend_visuals::build_color_ramp_nearest(base, frontend_visuals::RAMP_TINT_RGB, &|rgb| {
            matcher.nearest(rgb)
        })
    };
    let scheme = frontend_visuals::MENU_SCHEME_ALT_RGB;
    let white = ramp(scheme[0]);
    let red = ramp(scheme[2]);
    let green = ramp(scheme[4]);
    let blue = ramp(scheme[6]);
    let yellow = ramp(scheme[8]);
    let orange = ramp(scheme[10]);
    let light = ramp(scheme[14]);
    // 'x' = green record +8: green[8..24] then the first eight bytes of
    // the blue record that follows it in the blob.
    let mut x_ramp = [0u8; 24];
    x_ramp[..16].copy_from_slice(&green[8..24]);
    x_ramp[16..].copy_from_slice(&blue[..8]);
    // 'd' = light record +4: light[4..24] then the first four code bytes
    // after the blob (00 21 35 a0 - the ramp builder's own prologue).
    let mut dim_ramp = [0u8; 24];
    dim_ramp[..20].copy_from_slice(&light[4..24]);
    dim_ramp[20..].copy_from_slice(&[0, 33, 53, 160]);
    [white, light, x_ramp, dim_ramp, red, green, blue, yellow, orange]
}

pub(crate) fn text_color_slot(color: fontmgr::TextColor) -> usize {
    match color {
        fontmgr::TextColor::White => 0,
        fontmgr::TextColor::Light => 1,
        fontmgr::TextColor::X => 2,
        fontmgr::TextColor::Dim => 3,
        fontmgr::TextColor::Red => 4,
        fontmgr::TextColor::Green => 5,
        fontmgr::TextColor::Blue => 6,
        fontmgr::TextColor::Yellow => 7,
        fontmgr::TextColor::Orange => 8,
    }
}

fn row_columns_beaten(grid: &[u8; GRID_LEN], row: usize, mut columns: std::ops::RangeInclusive<usize>) -> bool {
    columns.all(|column| grid[row * GRID_COLS + column] == GRID_BEATEN)
}

fn campaign_complete(grid: &[u8; GRID_LEN], row: usize) -> bool {
    row_columns_beaten(grid, row, 1..=8)
}

fn training_complete(grid: &[u8; GRID_LEN]) -> bool {
    row_columns_beaten(grid, 1, 1..=5)
}

fn special_operations_complete(grid: &[u8; GRID_LEN]) -> bool {
    (1..=6).all(|row| grid[row * GRID_COLS] == GRID_BEATEN)
}

fn silver_operations_complete(grid: &[u8; GRID_LEN]) -> bool {
    (2..=5).all(|row| campaign_complete(grid, row))
}

fn gold_operations_complete(grid: &[u8; GRID_LEN]) -> bool {
    (6..=9).all(|row| campaign_complete(grid, row)) && campaign_complete(grid, 0)
}

fn completion_action_beaten(token: &str, grid: &[u8; GRID_LEN]) -> bool {
    let upper = token.to_ascii_uppercase();
    match upper.as_str() {
        "MIS1" => training_complete(grid),
        "MIS2" => campaign_complete(grid, 2),
        "MIS3" => campaign_complete(grid, 3),
        "MIS4" => campaign_complete(grid, 4),
        "MIS5" => campaign_complete(grid, 5),
        "MIS6" => campaign_complete(grid, 6),
        "MIS7" => campaign_complete(grid, 7),
        "MIS8" => campaign_complete(grid, 8),
        "MIS9" => campaign_complete(grid, 9),
        "MIS0" => campaign_complete(grid, 0),
        "CAM1" => silver_operations_complete(grid),
        "CAM2" => gold_operations_complete(grid),
        "MISA" => special_operations_complete(grid),
        _ => false,
    }
}

enum AppMode {
    Menu,
    Mission {
        session: MissionSession,
        palette: Box<[[u8; 3]; 256]>,
        /// Multiplayer network session attached when this mission was
        /// launched from the multiplayer lobby - staged through the TLS
        /// channel for each `advance_pointer`, exactly like `DirectMissionHost`.
        net: Option<crate::net_client::NetSession>,
    },
    Cinematic(cinematic::CinematicPlayback),
}

struct GameApp {
    assets: Vfs,
    mode: AppMode,
    screen: MenuScreen,
    selected: usize,
    keybinds: Keybinds,
    /// Host gamepad configuration shared with the mission session. The
    /// frontend consumes only its menu-navigation fields; flight axes and
    /// weapon buttons stay mission-side.
    gamepad_settings: input::GamepadSettings,
    /// Shell-side device/SDL mapping configuration for joysticks and HOTAS
    /// devices that need physical-element translation before sampling.
    gamepad_host_config: cg_shell::GamepadHostConfig,
    gamepad_devices: Vec<cg_shell::GamepadDeviceInfo>,
    soundbank_selection: Option<String>,
    soundbank_candidates: Vec<SoundbankMenuCandidate>,
    zoom_presets: Vec<u32>,
    view_cycle: Vec<u8>,
    /// Hold-to-scroll state for gamepad menu navigation: per-direction
    /// hold counters driving the delay-then-repeat step cadence.
    menu_pad_nav: input::MenuPadNav,
    /// `[menu] map_free_pan` - host-side deviation from the oracle's
    /// recenter-on-selection map behavior; applied to each preflight flow
    /// at `enter_preflight`.
    menu_map_free_pan: bool,
    /// Frontend copy of the control/flight options displayed by HOST CONFIG.
    /// Missions reload the persisted file at construction; menu edits write
    /// before launch, so this copy is presentation state rather than a second
    /// source of truth.
    flight_tuning: FlightTuning,
    /// `[vehicle] invert_reverse_steering` config preference, re-applied
    /// to the ground roster profiles whenever the registry rebuilds.
    ground_invert_reverse_steering: bool,
    configured_resolution: (usize, usize),
    keybind_selected: usize,
    keybind_capture: Option<usize>,
    keybind_capture_wait_release: bool,
    /// Gamepad positions sampled when capture opened. Axis capture accepts
    /// movement away from this baseline rather than raw absolute positions,
    /// so an unsigned trigger axis resting at normalized -1 cannot capture
    /// itself before the user pulls it.
    keybind_capture_axis_baseline: cg_shell::GamepadState,
    /// Modifier key currently being considered as a bare-modifier capture.
    /// It becomes the binding only if every key is released without a
    /// non-modifier key completing a chord first.
    keybind_capture_modifier: Option<Key>,
    /// Negotiated frontend visuals for the NAME roster family - its own
    /// palette/artwork bundle because the oracle picks COM_BK01 as this
    /// screen's backdrop and renegotiates the working palette per screen.
    visuals_name: MenuVisuals,
    /// Negotiated frontend visuals for the MAIN duty-roster and training
    /// record family - the CMOFLUFF/CMOFLUF2 backdrop set.
    visuals_main: MenuVisuals,
    /// Negotiated frontend visuals for the briefing/map/loadout preflight
    /// family, rebuilt whenever a mission's overview-map artwork joins the
    /// palette negotiation.
    visuals_preflight: MenuVisuals,
    /// Negotiated visuals for the mission-loading transition: the oracle
    /// reloads PANEL_OB over CMOFLUF2.PCX before reading the mission `.INF`,
    /// so the loading interstitial has its own palette/index space rather
    /// than borrowing the preflight cockpit-screen palette.
    visuals_loading: MenuVisuals,
    /// Lazily negotiated CREDITS.PCX palette/artwork bundle. Credits is
    /// entered rarely, and its oracle family is seeded from the MAIN-family
    /// palette carry at the moment the action runs.
    visuals_credits: Option<MenuVisuals>,
    /// Prototype fallback screens keep the hand-authored palette their
    /// hardcoded color indices were drawn for.
    visuals_fallback: MenuVisuals,
    /// Selected four-letter mission token threaded from menu selection
    /// through preflight, launch, restart, and the BAR0 pause menu. The
    /// oracle copies the lowercase token into the `1234.POS`/`.INF`/`.ORD`/
    /// `.JIM` asset templates at dispatch; the VFS layer is
    /// case-insensitive, so the host carries the uppercase spelling.
    mission_token: String,
    /// Preflight resources and mutable loadout state for the selected
    /// mission. The prototype visual screen only exposes a summary; the
    /// state is threaded into mission construction so the oracle store
    /// overwrite path is live before object initialization.
    preflight: Option<cg_mission::PreflightMission>,
    /// Screen-sequence state machine for the pre-mission preflight flow
    /// (briefing → map → loadout → mission loading). Rebuilt every time a
    /// mission token is activated because the briefing pages, overview-map
    /// artwork, and loading text are per-mission resources.
    preflight_flow: Option<PreflightFlow>,
    /// Mission token backing the active preflight flow. Multiplayer loadout
    /// selection can differ from the single-player menu selection token.
    preflight_token: String,
    /// True while preflight is being used as the multiplayer lobby loadout
    /// editor: completion publishes stores to the server and returns to the
    /// lobby instead of building/launching a local mission.
    preflight_mp_loadout: bool,
    /// Aircraft-row index the preflight loadout state was last platform-
    /// seeded for. The per-frame housekeeping compares the flow selection
    /// against this lane: a changed index installs the newly selected
    /// platform's default fit (a ground vehicle's roster hardpoint loadout,
    /// or the mission-header targets back on an aircraft row). Reset at
    /// every preflight entry so the fresh loadout state re-seeds even when
    /// the persisted selection restores the same row.
    preflight_loadout_index: Option<usize>,
    /// Flyable-aircraft registry: the baked cg-aircraft roster adapted
    /// into owned menu rows, rebuilt every time preflight is entered.
    helicopters: Vec<crate::helicopters::HelicopterDefinition>,
    /// Selected aircraft id. The preflight aircraft page edits this as part
    /// of the loadout walk-through; launch resolves it against the registry
    /// with a Comanche fallback. Session state only - never persisted.
    helicopter_selection: String,
    /// Aircraft whose default ordnance target has been installed in the
    /// active preflight loadout. `None` forces exactly one initialization on
    /// entry; afterwards only an actual selection change resets the pilot's
    /// manual edits.
    preflight_loadout_aircraft: Option<String>,
    /// Oracle modal-loop cadence divider: `loadout_screen_run` 004bc380
    /// runs one redraw+dispatch iteration per ~33 ms - it spins until
    /// DAT_004e8590 advances 4 of its 120 Hz units - while the shell feeds
    /// 60 Hz quanta. Preflight iterates on every second quantum; key events
    /// and mouse edges arriving on the off-quanta buffer here so nothing
    /// is dropped (held buttons and cursor position stay level state).
    preflight_tick_phase: bool,
    preflight_pending_events: Vec<Key>,
    preflight_pending_mouse: cg_shell::MouseState,
    /// Mission session built when the preflight flow reaches the loading
    /// interstitial. Consumed by the launch edge instead of rebuilding;
    /// cleared whenever preflight is (re)entered or exited.
    pending_launch: Option<(MissionSession, Box<[[u8; 3]; 256]>)>,
    /// Shipping FONTMGR font bank in oracle bank order. At the 320×200 menu
    /// resolution the resolution-class offset is zero, so `|0`..`|8` index
    /// this table directly.
    menu_fonts: MenuFonts,
    /// Training-flight mission tokens available in the asset stack. The
    /// oracle's `>MIS1` menu lists c1m1..c1m6 with grid-colored lock states;
    /// the campaign grid is a later milestone, so the skeleton lists every
    /// training mission whose `.MIS` file actually loads.
    training_missions: Vec<String>,
    /// Parsed WC3.MNU tables when the retail script is present in the asset
    /// stack. The FONTMGR skeleton loads and parses the table set; the
    /// hardcoded prototype screen tree remains the driver until the full
    /// interpreter lands.
    mnu: Option<fontmgr::MnuTables>,
    /// Frontend digitized-music output. Byte-verified context: the
    /// INTROL/INTROR + LOOPL/LOOPR stereo pairs are the menu/preflight
    /// soundtrack ONLY - mission setup stops this path, and the loop
    /// restarts when the main-menu path is re-entered.
    menu_audio: Option<(rodio::OutputStream, rodio::OutputStreamHandle)>,
    menu_music_sink: Option<rodio::Sink>,
    /// Active retail credits roll. Owns the scroll position, parsed FONTMGR
    /// lines, and the optional CREDITS.MPL MIDI playback while the screen
    /// is open.
    credits: Option<credits::CreditsPlayback>,
    /// Game/install directory the persistence pair lives in - the oracle
    /// writes `C3.SAV`/`C3.NAM` next to the executable; the host equivalent
    /// is the mounted asset directory.
    game_dir: PathBuf,
    /// Loaded persistence pair: the 64-byte FONTMGR preference image and
    /// the 1748-byte pilot/career image. Both are written back whenever a
    /// mission session unwinds, matching `savegame_file_write` 004c1a7e.
    save_files: savefiles::SaveFiles,
    /// Campaign-completion cinematic follow-up. Oracle completion playback
    /// always falls through to the automatic SERV service-record screen at
    /// 004bf5c2, whether the video finishes or is keyboard-skipped.
    cinematic_service_followup: bool,
    /// Oracle 004c1c6c outer loop: overview playback restarts at stream end
    /// and leaves only through the input queue. Campaign-completion KDVs use
    /// the same player shell for one finite play instead.
    cinematic_loops: bool,
    /// Live FONTMGR variable bank. This is exactly the preference-image
    /// bytes while the frontend is running; activation writes are copied
    /// back into `save_files.prefs` before the next opportunistic write.
    menu_vars: fontmgr::MenuVars,
    /// Oracle menu navigation stack. NAME is the roster root, MAIN the duty
    /// roster; mission/campaign records push and ESC pops.
    script_stack: Vec<String>,
    /// Script record that launched the current preflight/mission. It is
    /// restored when preflight backs out and after a single-player debrief
    /// exit so the player lands on the mission picker they came from.
    preflight_return: Option<String>,
    /// Host user-mission library rows backing the generated `>USER` record.
    /// Retail `.MRF` archives always launch their fixed `USER.MIS` member;
    /// the host browser additionally exposes every mission stem in `.PFF`
    /// editor exports and loose mission directories.
    user_missions: Vec<user_missions::UserMissionEntry>,
    /// Archive scan/open problems shown as footer text in the user browser.
    user_mission_scan_errors: Vec<String>,
    /// Page of the generated user-mission record currently installed in the
    /// MNU table image.
    user_mission_page: usize,
    /// Activation token of the selected user-mission row. The generated row
    /// token is preserved separately because it encodes the discovery index
    /// rather than the mission stem.
    user_mission_action: Option<String>,
    /// Oracle fixed-width line editor active on a NAME/PHON/CMAC record.
    menu_text_editor: Option<MenuTextEditor>,
    /// Multiplayer join/lobby state - `Some` while the MP screen is open.
    mp: Option<MpJoin>,
    /// Join context preserved across a networked mission so a debrief exit
    /// can land back on the multiplayer lobby screen (the oracle's command
    /// 0x0e returns to the session flow, not the frontend roster). The
    /// in-mission `NetClient` is consumed by the multiplayer session, so this
    /// snapshot carries only the browse/join fields needed to re-enter.
    mp_return: Option<MpJoin>,
    /// Row selection within the multiplayer screen.
    mp_selected: usize,
    /// Options screen state: the highlighted entry on the current
    /// `OptionsPage` (page-local index) and the page itself - sub-pages
    /// keep `options_return` untouched so ESC always lands back on the
    /// screen Options was launched from.
    options_selected: usize,
    options_page: OptionsPage,
    /// Screen the Options page returns to on ESC - the script record it was
    /// launched from, or the prototype Main screen.
    options_return: Option<MenuScreen>,
    options_text_edit: Option<OptionsTextEdit>,
    /// Immediate parent of the keybind editor - the Options screen -
    /// restored on ESC exactly like the other host screens' back edges.
    keybinds_return: MenuScreen,
    /// `[enhancements]` toggles as edited on the Options screen. Persisted
    /// to comanche.cfg; mission setup re-reads the file at launch, so this
    /// copy only drives the menu rows' displayed state.
    enhancements: config_store::EnhancementSettings,
    /// Adapter/surface sample-count capabilities reported by the shell. The
    /// frontend uses them to hide unsupported MSAA choices and forwards them
    /// into mission sessions as they run.
    gpu_capabilities: cg_shell::GpuDisplayCapabilities,
    /// `[video] show_fps` as edited on the Options → Video page. Persisted
    /// to comanche.cfg; mission setup ORs it with the `--fps` flag.
    show_fps: bool,
    /// `[tuning]` gameplay profiles as edited on the Options → Gameplay
    /// Tuning pages. Persisted to comanche.cfg; mission setup reads the
    /// file at launch. Multiplayer lobbies ignore this entirely - the
    /// server-authoritative START modifiers are the only tuning source
    /// in a networked match, and this value is exactly what was there
    /// before joining.
    gameplay_tuning: cg_core::sim::GameplayTuning,
    /// Short-lived host notice for locked missions and unimplemented tokens.
    notice: Option<String>,
    /// Palette as presented: the active screen family's palette with the
    /// runtime video-variable bank's gamma index applied - the same
    /// BAR6 `|L+6` transform the mission host performs, covering the
    /// frontend side of the shared C3.SAV variable image.
    display_palette: Box<[[u8; 3]; 256]>,
    applied_gamma: u8,
}

/// Probe the asset stack for the training missions of the oracle `>MIS1`
/// menu (c1m1..c1m6). Missions whose `.MIS` file is absent simply do not
/// appear, matching the oracle behavior that a menu line for a missing
/// asset can never launch. C1M1 is always appended as a last resort so the
/// menu is never empty - the launch error path then reports the missing
/// assets exactly as a direct mission invocation would.
fn probe_training_missions(assets: &mut Vfs) -> Vec<String> {
    let mut missions = Vec::new();
    for index in 1..=6 {
        let token = format!("C1M{index}");
        if let Ok(Some(_)) = assets.extract(&format!("{token}.MIS")) {
            missions.push(token);
        }
    }
    if missions.is_empty() {
        missions.push("C1M1".to_string());
    }
    missions
}

/// Replace the first run of x placeholder characters in an MNU fixed-table
/// line with runtime string contents, preserving any prefix/suffix escapes.
fn replace_x_placeholder(label: &str, replacement: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    let mut replaced = false;
    for ch in label.chars() {
        if ch == 'x' && !replaced {
            if !in_run {
                out.push_str(replacement);
                in_run = true;
            }
            continue;
        }
        if in_run {
            in_run = false;
            replaced = true;
        }
        out.push(ch);
    }
    out
}

/// Parse PL00-PL09 fixed-table activation tokens into slot numbers.
fn parse_pl_slot(token: &str) -> Option<usize> {
    let bytes = token.as_bytes();
    if bytes.len() == 4
        && bytes[0] == b'P'
        && bytes[1] == b'L'
        && bytes[2].is_ascii_digit()
        && bytes[3].is_ascii_digit()
    {
        Some(((bytes[2] - b'0') * 10 + (bytes[3] - b'0')) as usize)
    } else {
        None
    }
}

fn editor_key_ascii(key: Key) -> Option<u8> {
    let name = format!("{key:?}");
    if let Some(letter) = name.strip_prefix("Key") {
        let mut chars = letter.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if ch.is_ascii_alphabetic() {
                return Some(ch.to_ascii_uppercase() as u8);
            }
        }
    }
    if let Some(digit) = name.strip_prefix("Digit") {
        let mut chars = digit.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if ch.is_ascii_digit() {
                return Some(ch as u8);
            }
        }
    }
    // Numpad digits share the same single-character shape ("Numpad0"..).
    if let Some(digit) = name.strip_prefix("Numpad") {
        let mut chars = digit.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if ch.is_ascii_digit() {
                return Some(ch as u8);
            }
        }
    }
    match key {
        Key::Space => Some(b' '),
        Key::Minus | Key::NumpadSubtract => Some(b'-'),
        Key::Period | Key::NumpadDecimal => Some(b'.'),
        Key::Quote => Some(b'\''),
        _ => None,
    }
}

/// Multiplayer field entry: `editor_key_ascii` plus the host:port colon -
/// `;` maps to `:` directly since a bare semicolon is meaningless in a
/// `host:port` string.
fn mp_key_ascii(key: Key) -> Option<u8> {
    match key {
        Key::Semicolon => Some(b':'),
        Key::NumpadDecimal => Some(b'.'),
        _ => editor_key_ascii(key),
    }
}

/// Player/network-supplied text spliced into a generated record line. The
/// FONTMGR expander consumes `|`, `{`, `}`, and `~` as markup, so they are
/// stripped here - a server address or callsign can never corrupt the
/// record body. The FNT painter is byte-oriented, so non-ASCII input would
/// paint its UTF-8 bytes as unrelated glyphs; dashes fold to ASCII hyphen
/// and anything else outside ASCII is dropped.
fn mp_text(text: &str) -> String {
    text.chars()
        .filter_map(|ch| match ch {
            '|' | '{' | '}' | '~' => None,
            '\u{2013}' | '\u{2014}' => Some('-'),
            ch if ch.is_ascii() => Some(ch),
            _ => None,
        })
        .collect()
}

/// Install one airframe's preflight loadout constraints before any counts
/// are restored or reset. The ordering matters: hardpoint geometry and caps
/// must already reflect the aircraft when a server-mirrored manual loadout
/// is rebuilt, or stores legal on that aircraft can be clipped against the
/// Comanche's smaller oracle table.
fn configure_preflight_loadout_airframe(
    loadout: &mut cg_mission::LoadoutState,
    profile: cg_core::VehicleProfile,
) {
    loadout.set_efams_capable(profile.efams_capable);
    loadout.set_hardpoint_geometry(
        usize::from(profile.base_hardpoints),
        usize::from(profile.efams_hardpoints),
    );
    let cap_lane = |value: i64| value.clamp(0, i64::from(u16::MAX)) as u16;
    if let Some(caps) = profile.store_caps {
        loadout.set_store_caps([
            cap_lane(caps.hellfires),
            cap_lane(caps.stingers),
            cap_lane(caps.rockets),
        ]);
    } else {
        loadout.set_store_caps([u16::MAX; 3]);
    }
}

/// Restore one previously published loadout against its owning airframe.
/// Keeping the constraint install and store rebuild in one ordered primitive
/// prevents the oracle Comanche's smaller default geometry from clipping a
/// wide manual fit before the correct airframe is active.
fn restore_preflight_loadout_for_airframe(
    loadout: &mut cg_mission::LoadoutState,
    profile: cg_core::VehicleProfile,
    stores: cg_mission::LoadoutStores,
) {
    configure_preflight_loadout_airframe(loadout, profile);
    loadout.apply_stores(stores);
}

/// Compact lobby display for one store selection. Absent means the
/// construction default loadout rather than an empty aircraft.
fn loadout_summary(stores: Option<cg_mission::LoadoutStores>) -> String {
    match stores {
        Some(stores) => format!(
            "R{} S{} H{}",
            stores.rockets, stores.stingers, stores.hellfires
        ),
        None => "default".to_string(),
    }
}

/// Lobby display label for the platform a roster entry drives. The server
/// normalizes the Comanche to an absent field, so absence resolves through
/// the same shared-roster fallback as a present selection id.
fn aircraft_summary(aircraft: Option<&str>) -> &'static str {
    crate::helicopters::embedded_multiplayer_display_name(
        aircraft.unwrap_or(crate::helicopters::COMANCHE_ID),
    )
}

/// Start a lobby-list refresh for the committed server. The TCP connect,
/// request, and reply wait run on a worker so an unreachable or slow server
/// cannot freeze menu input/rendering; completion is harvested by
/// `GameApp::poll_mp_network_jobs` on a later ordinary menu quantum.
fn fetch_mp_lobbies(join: &mut MpJoin) {
    if join
        .list_job
        .as_ref()
        .is_some_and(|job| job.server == join.server)
    {
        join.status = "LOBBY LIST REFRESH IN PROGRESS".to_string();
        return;
    }
    let server = join.server.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let worker_server = server.clone();
    std::thread::spawn(move || {
        let result = crate::net_client::list_lobbies(&worker_server);
        let _ = tx.send((worker_server, result));
    });
    join.list_job = Some(MpListJob { server, rx });
    join.status = "CONTACTING SERVER...".to_string();
}

/// Leave the joined lobby (polite EXIT) and drop back to the browse list.
fn mp_leave_to_list(join: &mut MpJoin) {
    if let Some(mut client) = join.client.take() {
        let _ = client.send_exit();
    }
    join.ready = false;
    join.stage = MpStage::List;
    join.status = "LEFT LOBBY".to_string();
    fetch_mp_lobbies(join);
}

fn text_color_index(color: fontmgr::TextColor) -> u8 {
    match color {
        fontmgr::TextColor::White => 1,
        fontmgr::TextColor::Light => 1,
        fontmgr::TextColor::X => 4,
        fontmgr::TextColor::Dim => 2,
        fontmgr::TextColor::Red => 5,
        fontmgr::TextColor::Green => 3,
        fontmgr::TextColor::Blue => 7,
        fontmgr::TextColor::Yellow => 4,
        fontmgr::TextColor::Orange => 8,
    }
}

/// Draw interpreter color spans as one centered line. The prototype glyph
/// set is fixed-width at this scale, so span positioning is exact within
/// that presentation approximation.
fn draw_spans_centered(out: &mut [u8], spans: &[fontmgr::TextSpan], line_y: i32, selected: bool) {
    let text_width = spans
        .iter()
        .map(|span| span.text.trim_end().chars().count())
        .sum::<usize>() as i32
        * 4;
    let mut cursor_x = (320 - text_width) / 2;
    for span in spans {
        let text = span.text.trim_end();
        if text.is_empty() {
            continue;
        }
        let color = if selected {
            4
        } else {
            text_color_index(span.color)
        };
        draw_text(out, 320, 200, text, cursor_x, line_y, 1, color);
        cursor_x += text.chars().count() as i32 * 4;
    }
}

pub(crate) fn byte_chars(text: &str) -> impl Iterator<Item = u8> + '_ {
    // FONTMGR script bytes are decoded one byte to one scalar. Convert back
    // to those bytes rather than UTF-8 so high glyph-pair bytes retain their
    // identity for the FNT directory.
    text.chars().map(|ch| (ch as u32).min(255) as u8)
}

pub(crate) fn measure_menu_text(font: &FntFont, text: &str) -> i32 {
    byte_chars(text).map(|byte| font.advance_width(byte)).sum()
}

pub(crate) fn draw_menu_glyph_text(
    out: &mut [u8],
    width: usize,
    height: usize,
    font: &FntFont,
    start_x: i32,
    cell_top: i32,
    text: &str,
    ramp: &[u8; 24],
) {
    let mut cursor_x = start_x;
    for byte in byte_chars(text) {
        if let Some(glyph) = font.glyph(byte) {
            let top = cell_top + i32::from(glyph.y_offset);
            for row in 0..glyph.rows as usize {
                for col in 0..glyph.width as usize {
                    let intensity = glyph.pixel(col, row);
                    if intensity == 0 {
                        continue;
                    }
                    // Oracle color escapes install a compact four-entry pen
                    // table for sub-4bpp fonts: entry 1 is shade ramp[1],
                    // entry 2 is ramp[9], and entry 3 is palette zero. The
                    // glyph painter still indexes that table directly and
                    // writes the loaded byte, so pixel value 3 is a black
                    // outline/shadow pixel rather than transparency. Four-bit
                    // fonts instead receive the first sixteen ramp entries
                    // directly. Source bitmap value zero is the only
                    // transparent pixel.
                    let pen = if font.bits_per_pixel() >= 4 {
                        ramp[(intensity as usize).min(15)]
                    } else {
                        match intensity {
                            1 => ramp[1],
                            2 => ramp[9],
                            3 => 0,
                            _ => 0,
                        }
                    };
                    let pixel_x = cursor_x + col as i32;
                    let pixel_y = top + row as i32;
                    if pixel_x >= 0
                        && pixel_y >= 0
                        && pixel_x < width as i32
                        && pixel_y < height as i32
                    {
                        out[pixel_y as usize * width + pixel_x as usize] = pen;
                    }
                }
            }
        }
        cursor_x += font.advance_width(byte);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct OracleLineMeasure {
    pub(crate) width: i32,
    pub(crate) cell_height: i32,
    pub(crate) baseline_offset: i32,
}

/// Measure one expanded line with the oracle FONTMGR rules: every glyph
/// advance includes trailing inter-character spacing, then one spacing unit
/// of the final active font is removed at end-of-line. Line height and
/// baseline are the maxima across the persistent initial font and every font
/// bank selected by the line.
pub(crate) fn measure_menu_spans_oracle(
    fonts: &MenuFonts,
    spans: &[fontmgr::TextSpan],
    initial_font_digit: u8,
    separator: bool,
    font_shift: u8,
) -> Option<OracleLineMeasure> {
    if separator {
        return Some(OracleLineMeasure {
            width: 0,
            cell_height: 6,
            baseline_offset: 0,
        });
    }
    // Line height and baseline come from the font banks that actually
    // render the line's spans. The persistent initial bank only matters
    // for escape-only lines with no spans: a `|0` footer following `|1`
    // item lines is a small-font line in the oracle captures even though
    // bank 1 was still selected when the line began.
    let initial = fonts.bank_shifted(initial_font_digit, font_shift)?;
    let mut cell_height = 0i32;
    let mut baseline_offset = 0i32;
    let mut width = 0i32;
    let mut final_font = initial;
    for span in spans {
        let font = fonts.bank_shifted(span.font_digit, font_shift)?;
        final_font = font;
        cell_height = cell_height.max(i32::from(font.cell_height));
        baseline_offset = baseline_offset.max(i32::from(font.baseline_offset));
        width += measure_menu_text(font, &span.text);
    }
    if cell_height == 0 {
        cell_height = i32::from(initial.cell_height);
        baseline_offset = i32::from(initial.baseline_offset);
    }
    if width > 0 {
        width = (width - i32::from(final_font.horizontal_spacing)).max(0);
    }
    Some(OracleLineMeasure {
        width,
        cell_height,
        baseline_offset,
    })
}

/// Draw spans at an oracle baseline coordinate. Each font converts the shared
/// line baseline through its own baseline-offset byte, which is what permits
/// mixed-size fonts on one line to sit on the same baseline.
pub(crate) fn draw_menu_spans_at_baseline(
    out: &mut [u8],
    width: usize,
    height: usize,
    fonts: &MenuFonts,
    ramps: &[[u8; 24]; 9],
    spans: &[fontmgr::TextSpan],
    mut cursor_x: i32,
    baseline_y: i32,
    font_shift: u8,
) -> bool {
    for span in spans {
        let Some(font) = fonts.bank_shifted(span.font_digit, font_shift) else {
            return false;
        };
        draw_menu_glyph_text(
            out,
            width,
            height,
            font,
            cursor_x,
            font.cell_top_for_baseline(baseline_y),
            &span.text,
            &ramps[text_color_slot(span.color)],
        );
        cursor_x += measure_menu_text(font, &span.text);
    }
    true
}

impl GameApp {
    fn new(mut assets: Vfs, game_dir: PathBuf) -> Self {
        // Startup persistence read of `menu_shell` init: each file falls
        // back independently when missing or malformed.
        let save_files = savefiles::load(&game_dir);
        let menu_fonts = MenuFonts::load(&mut assets);
        // Each frontend screen family negotiates its own working palette
        // from the artwork it actually displays, matching the oracle's
        // per-screen PALMGR negotiation.
        // Screen families negotiate in the oracle's order - NAME roster,
        // MAIN duty roster, then preflight - and each seeds usage slot 18
        // with the masked palette[18] leftover of the previous family's
        // last registered image. The NAME family is first, so its seed is
        // black.
        let visuals_name = load_script_visuals(
            &mut assets,
            &["COM_BK01.PCX", "CMOFLUFF.PCX", "CMOFLUF2.PCX"],
            [0, 0, 0],
        );
        let visuals_main = load_script_visuals(
            &mut assets,
            &["CMOFLUFF.PCX", "CMOFLUF2.PCX", "COM_BK01.PCX"],
            visuals_name.palette_carry(),
        );
        let visuals_preflight = load_preflight_visuals(&mut assets, visuals_main.palette_carry());
        // Mission launch leaves the preflight modal and immediately invokes
        // the screen-transition loader with CMOFLUF2.PCX (004bf7f1..004bf7fb)
        // before the `.INF` `>TEXT` block is read. That is a separate screen
        // family with its own PALMGR negotiation, seeded by the preflight
        // family's palette carry.
        let visuals_loading = load_script_visuals(
            &mut assets,
            &["CMOFLUF2.PCX"],
            visuals_preflight.palette_carry(),
        );
        let visuals_fallback = MenuVisuals::fixed(None);
        let config = config_store::load_config();
        let keybinds = input::unified_keybinds(config.as_ref());
        let gamepad_settings = input::GamepadSettings::from_config(config.as_ref());
        let gamepad_host_config = input::gamepad_host_config(config.as_ref());
        let flight_tuning = FlightTuning::from_config(config.as_ref());
        let enhancements = config_store::EnhancementSettings::from_config(config.as_ref());
        let show_fps = config
            .as_ref()
            .is_some_and(|config| config.bool_or("video", config_store::SHOW_FPS_KEY, false));
        let configured_resolution = configured_file_resolution().unwrap_or((1280, 800));
        let training_missions = probe_training_missions(&mut assets);
        // Retail plaintext script loading: the bytes are byte-oriented text
        // with FONTMGR glyph-pair bytes in the high/control range, so the
        // parser uses the lossless byte-to-scalar decode rather than UTF-8
        // lossy replacement. The NoVa trailer step is a no-op for this file.
        let mnu = assets
            .extract("WC3.MNU")
            .ok()
            .flatten()
            .map(|bytes| fontmgr::MnuTables::parse(&fontmgr::decode_script_bytes(&bytes)));
        let mission_token = training_missions
            .first()
            .cloned()
            .unwrap_or_else(|| "C1M1".to_string());
        let mut menu_vars = fontmgr::MenuVars::from_bytes(save_files.prefs.bytes);
        // Oracle hardware detection sets B bit 7 when the campaign CD is
        // present; the reimplementation mounts the same campaign assets from
        // the local PFF stack, so a successfully loaded retail script implies
        // that the CD-dependent single-player entries are available.
        if mnu.is_some() {
            menu_vars.set("B", menu_vars.get("B") | 128);
        }
        let scripted = mnu
            .as_ref()
            .is_some_and(|tables| tables.record("NAME").is_some());
        // Ground-vehicle driving preferences: per-player overrides on the
        // roster defaults, read once at startup and re-applied whenever
        // the registry rebuilds for a preflight walk-through.
        let ground_invert_reverse_steering = config
            .as_ref()
            .map_or(true, |config| config.bool_or("vehicle", "invert_reverse_steering", true));
        let mut helicopters = crate::helicopters::load_helicopter_registry();
        crate::helicopters::apply_ground_preferences(
            &mut helicopters,
            ground_invert_reverse_steering,
        );
        let screen = if scripted {
            MenuScreen::Script("NAME".to_string())
        } else {
            MenuScreen::Main
        };
        let script_stack = if scripted {
            vec!["NAME".to_string()]
        } else {
            Vec::new()
        };
        Self {
            assets,
            mode: AppMode::Menu,
            screen,
            selected: 0,
            keybinds,
            gamepad_settings,
            gamepad_host_config,
            gamepad_devices: Vec::new(),
            soundbank_selection: None,
            soundbank_candidates: Vec::new(),
            zoom_presets: crate::camera::DEFAULT_ZOOM_PRESETS.to_vec(),
            view_cycle: crate::camera::DEFAULT_VIEW_CYCLE.to_vec(),
            menu_pad_nav: input::MenuPadNav::default(),
            menu_map_free_pan: config
                .as_ref()
                .is_some_and(|config| config.bool_or("menu", "map_free_pan", false)),
            flight_tuning,
            ground_invert_reverse_steering,
            configured_resolution,
            keybind_selected: 0,
            keybind_capture: None,
            keybind_capture_wait_release: false,
            keybind_capture_axis_baseline: cg_shell::GamepadState::default(),
            keybind_capture_modifier: None,
            visuals_name,
            visuals_main,
            visuals_preflight,
            visuals_loading,
            visuals_credits: None,
            visuals_fallback,
            preflight_token: mission_token.clone(),
            mission_token,
            preflight: None,
            preflight_flow: None,
            preflight_mp_loadout: false,
            preflight_loadout_index: None,
            helicopters,
            // Session-scoped selection: every preflight walk-through starts
            // at the Comanche and the pilot picks the airframe in the
            // loadout flow. Nothing of the choice persists to comanche.cfg.
            helicopter_selection: crate::helicopters::COMANCHE_ID.to_string(),
            preflight_loadout_aircraft: None,
            preflight_tick_phase: false,
            preflight_pending_events: Vec::new(),
            preflight_pending_mouse: cg_shell::MouseState::default(),
            pending_launch: None,
            menu_fonts,
            training_missions,
            mnu,
            menu_audio: None,
            menu_music_sink: None,
            credits: None,
            game_dir,
            save_files,
            cinematic_service_followup: false,
            cinematic_loops: false,
            menu_vars,
            script_stack,
            preflight_return: None,
            user_missions: Vec::new(),
            user_mission_scan_errors: Vec::new(),
            user_mission_page: 0,
            user_mission_action: None,
            menu_text_editor: None,
            mp: None,
            mp_return: None,
            mp_selected: 0,
            options_selected: 0,
            options_page: OptionsPage::Hub,
            options_return: None,
            options_text_edit: None,
            keybinds_return: MenuScreen::Options,
            enhancements,
            gpu_capabilities: cg_shell::GpuDisplayCapabilities::default(),
            show_fps,
            gameplay_tuning: config_store::tuning_from_config(config.as_ref()),
            notice: None,
            display_palette: Box::new([[0u8; 3]; 256]),
            // 0xff never matches a real gamma index, so the first advance
            // always rebuilds the presented palette.
            applied_gamma: 255,
        }
    }

    /// Opportunistic whole-image write of both persistence files - the
    /// oracle has no explicit save command; `savegame_file_write` 004c1a7e
    /// rewrites both files whenever the in-game escape-menu shell unwinds.
    fn persist(&self) {
        if let Err(paths) = savefiles::write(&self.game_dir, &self.save_files) {
            for path in paths {
                eprintln!("warning: could not write {}", path.display());
            }
        }
    }

    /// `mission_score_accumulate` 004b76e0 host half, run once per outgoing
    /// mission session when the shell unwinds. Career totals accumulate on
    /// any terminal mission end; the grid 'b' write is wins only.
    fn record_mission_unwind(
        &mut self,
        kind: Option<MissionEndKind>,
        ticks: i64,
        kill_stats: cg_core::PlayerKillStats,
        mission_target_kills: i32,
        cheat_counter: u32,
    ) {
        if let Some(kind) = kind {
            let pilot = (self.save_files.career.selected_pilot as usize).min(PILOT_SLOTS - 1);
            let win = kind == MissionEndKind::Win;
            let flight_ticks = ticks.max(0) as u32;
            let score = mission_score(
                mission_target_kills.max(0) as u32,
                kill_stats.targets,
                kill_stats.others,
                kill_stats.fratricide,
                win,
                cheat_counter,
            );
            self.save_files.career.accumulate_career(
                pilot,
                score,
                flight_ticks,
                kill_stats.enemy_kills(),
            );
            if win {
                if let Some((row, col)) = mission_grid_position(&self.mission_token) {
                    self.save_files.career.mark_mission_beaten(pilot, row, col);
                }
            }
        }
        self.persist();
    }

    /// Effective frontend digitized-music gain. GA selects the oracle packed
    /// per-voice control byte, while G is the oracle digitized-output Windows
    /// mixer-line master applied after that software-mixer chain.
    fn frontend_digitized_music_gain(&self) -> f32 {
        let voice = audio::menu_music_output_gain(self.save_files.prefs.menu_music_index());
        let master = audio::oracle_os_mixer_volume_word(self.save_files.prefs.sound_volume_index())
            as f32
            / f32::from(u16::MAX);
        voice * master
    }

    /// Start the frontend music: INTRO stereo pair once into the LOOPL/LOOPR
    /// stereo loop. The oracle plays the mono left/right halves panned hard
    /// left (pan index 0x40) and hard right (0xc0); interleaving them into
    /// one stereo stream reproduces those cardinal pan coefficients exactly.
    /// Volume is the nonlinear menu-music table at the GA index (default 3,
    /// control byte 0x1f), passed through the oracle mixer amplitude chain
    /// and then scaled by the oracle G digitized-output master.
    fn start_menu_music(&mut self) {
        if self.menu_music_sink.is_some() {
            return;
        }
        let Some((_, handle)) = self.menu_audio.as_ref() else {
            return;
        };
        let mut stereo = |left_name: &str, right_name: &str| -> Option<(Vec<f32>, u32)> {
            let left = self.assets.extract(left_name).ok()??;
            let right = self.assets.extract(right_name).ok()??;
            let left = audio::decode_wav(&left)?;
            let right = audio::decode_wav(&right)?;
            Some((
                audio::interleave_stereo(&left.samples, &right.samples),
                left.rate,
            ))
        };
        let Some((loop_samples, rate)) = stereo("LOOPL.WAV", "LOOPR.WAV") else {
            return;
        };
        let Ok(sink) = rodio::Sink::try_new(handle) else {
            return;
        };
        if let Some((intro_samples, _)) = stereo("INTROL.WAV", "INTROR.WAV") {
            sink.append(rodio::buffer::SamplesBuffer::new(2, rate, intro_samples));
        }
        sink.append(rodio::buffer::SamplesBuffer::new(2, rate, loop_samples).repeat_infinite());
        // Menu-music volume index GA - FONTMGR variable byte 39 of the
        // preference block, defaulting to the oracle initial index 3. The
        // table byte is a packed-mixer control value: pass it through the
        // byte-exact hard-panned oracle amplitude chain rather than treating
        // it as a linear byte/0x80 host gain.
        sink.set_volume(self.frontend_digitized_music_gain());
        sink.play();
        self.menu_music_sink = Some(sink);
    }

    /// Stop the frontend WAV loop. Byte-verified: the digitized loop is the
    /// pre-launch soundtrack - mission setup resets samples and the loop
    /// must not sound once the mission is running.
    fn stop_menu_music(&mut self) {
        if let Some(sink) = self.menu_music_sink.take() {
            sink.stop();
        }
    }

    fn start_cinematic(&mut self, filename: &str, service_followup: bool, loops: bool) -> bool {
        let Some(data) = self.assets.extract(filename).ok().flatten() else {
            return false;
        };
        let Ok(mut playback) = cinematic::CinematicPlayback::new(data) else {
            return false;
        };
        self.stop_menu_music();
        if let Some((_, handle)) = &self.menu_audio {
            let master =
                audio::oracle_os_mixer_volume_word(self.save_files.prefs.sound_volume_index())
                    as f32
                    / f32::from(u16::MAX);
            playback.start_audio(handle, master);
        }
        self.cinematic_service_followup = service_followup;
        self.cinematic_loops = loops;
        self.mode = AppMode::Cinematic(playback);
        true
    }

    fn start_campaign_cinematic(&mut self, filename: &str) -> bool {
        self.start_cinematic(filename, true, false)
    }

    /// Oracle `~OVER`: Comanche Overview loops the loose HOVRVIEW KDV until
    /// keyboard/gamepad input returns to the same menu record. Unlike
    /// campaign-completion cinematics it has no automatic service-record
    /// follow-up.
    fn start_overview_cinematic(&mut self) -> bool {
        self.start_cinematic("HOVRVIEW.KDV", false, true)
    }

    /// Oracle completion flow after a campaign KDV: the dispatcher jumps to
    /// the service-record shell with the roster rooted at MAIN rather than
    /// returning to the mission picker. SERV then exits back to MAIN.
    fn enter_completion_service_record(&mut self) {
        if self
            .mnu
            .as_ref()
            .is_some_and(|tables| tables.record("SERV").is_some())
        {
            self.script_stack = vec!["NAME".to_string(), "MAIN".to_string()];
            self.enter_script_record("SERV");
        }
    }
}
