//! Pre-mission preflight screen sequence - briefing, overview map, loadout,
//! and mission-loading screens.
//!
//! Oracle anchor: `loadout_screen_run` 004bc380 (docs/specs/menu-flow-spec.md
//! §4). The oracle is one custom modal loop with mouse hit rectangles scaled
//! from a 640×480 design resolution and page activation switching between
//! control tables. This module implements the same three-screen sequence as
//! a keyboard-driven host state machine:
//!
//! ```text
//! briefing → map → loadout → mission loading → mission launch
//! ```
//!
//! The data half (`.ORD`/`.JIM` parsing, the count-cycle loadout model, and
//! the EFAMS hardpoint semantics) is oracle-exact in `cg-mission`; the
//! presentation here is an approximation built from the byte-exact frontend
//! chrome primitives - hit-rectangle positions, the `buttns.pcx`/`cc_scrn5.pcx`
//! artwork composite, and marker glyphs are documented oracle-visual gaps.

use std::cell::Cell;

use crate::draw2d::{draw_centered, fill_rect};
use crate::fontmgr::{self, MenuVars};
use crate::frontend_visuals::{self, MenuColors};
use crate::input;
use crate::menu_app::{
    byte_chars, draw_menu_glyph_text, draw_menu_spans_at_baseline, measure_menu_spans_oracle,
    text_color_slot, MenuFonts, OracleLineMeasure,
};
use cg_asset::FntFont;
use cg_mission::{
    JimFile, LoadoutState, OrdFile, OrdnanceFamily, INTERNAL_HARDPOINTS,
};
use cg_shell::{InputState, Key, MouseState};

/// Frames the mission-loading screen stays up before launch. The oracle
/// shows the `.INF` `>TEXT` block while assets load; host asset loading is
/// synchronous at launch time, so the screen is a fixed-countdown interstitial.
pub const LOADING_TICKS: u32 = 45;

/// The pre-mission screen sequence position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightPage {
    Briefing,
    Map,
    /// Host-added aircraft selection between the map and the loadout -
    /// no oracle counterpart; the oracle chain goes straight from the
    /// map to the loadout because the RAH-66 is the only flyable airframe.
    Aircraft,
    Loadout,
    Loading,
}

/// Result of one input frame fed to the preflight flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreflightOutcome {
    /// Still inside the preflight sequence.
    None,
    /// ESC on the first briefing page - return to the mission-select menu.
    ExitPreflight,
    /// The loading countdown completed - launch the mission.
    Launch,
}

/// Decoded overview-map artwork remapped into the menu palette.
#[derive(Debug, Clone)]
pub struct MapArt {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    /// Oracle `004528e0`-filtered 512×512 pan plane, built only for the
    /// per-mission `.ORD` overview-map image. The viewport blit wraps
    /// through it modulo the plane edge exactly like `004be0bc`.
    pub plane: Option<Vec<u8>>,
}

/// Oracle modal-loop semantics replicated from `loadout_screen_run`
/// 004bc380 + `loadout_input_dispatch` 004bd1b0 (menu-flow-spec §5): one
/// 10-dword control record per on-screen control - hit rect (inclusive on
/// both edges like `ui_mouse_hit_test` 004b85e5), a hotkey scancode in
/// dword[4]'s low byte, the dword[7] sign-bit disable, and the record byte
/// +0x11 latch that arms a 5-tick pressed highlight.
#[derive(Debug, Clone, Copy)]
struct ControlRecord {
    rect: input::HitRect,
    /// IBM set-1 scancode compared against the dequeued key byte
    /// (DAT_004bc374). `0xff` never matches a real key event.
    key: u8,
    /// Record dword[7] sign-bit clear.
    enabled: bool,
    /// Record byte +0x11 negative - arms DAT_004bc2a0/DAT_004bc2a4.
    flash_arm: bool,
    /// Record byte +0x11 == 0 - ANDed into the held-button tracker
    /// (DAT_004b86b2) on every hit, which manufactures a fresh press edge
    /// each frame while the button is held. Only the map edge strips
    /// carry 0x00; every other record keeps 0xff so presses stay edges.
    repeat: bool,
    /// Record byte +0x12 - cursor sprite variant selected by
    /// `ui_mouse_hit_test` while the pointer hovers the rect (0 =
    /// crosshair; the edge strips select the matching direction arrow).
    cursor: u8,
    action: PreflightAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreflightAction {
    /// Root-table BACK (004bd150) - carry flag out of the modal loop.
    ExitModal,
    /// Briefing ▲/▼ (004bd9f2/004bda1b) - the page-top stack.
    PageBack,
    PageForward,
    /// 004bda67 - install the map subpage table; also the loadout BACK.
    InstallMapPage,
    /// 004bdcc7 - map BACK reinstalls the briefing table and redraw.
    InstallBriefingPage,
    /// 004bd8f1 - map NEXT installs the loadout table, or launches
    /// directly when the fixed-loadout gate byte DAT_004bc375 is set.
    InstallLoadoutOrLaunch,
    /// Host addition - map NEXT installs the aircraft-selection page when
    /// the registry offers a choice; otherwise it falls straight through
    /// to the oracle loadout-or-launch behavior.
    InstallAircraftPage,
    /// Host addition - loadout BACK returns to the aircraft page when it
    /// is live, to the map page otherwise.
    BackFromLoadout,
    /// Host addition - aircraft-list selection moves with wraparound at
    /// the list ends, plus the mouse row pick.
    AircraftSelectPrev,
    AircraftSelectNext,
    AircraftPick(u8),
    /// 004bdb58/004bdb7a/004bdb39/004bdb67 - record selection moves are
    /// clamped, never wrapping.
    SelectFirst,
    SelectPrev,
    SelectNext,
    SelectLast,
    /// 004bdc77/004bdc73 - zoom toggle 1X/2X shares one body that pans the
    /// view by ±(interior_w/4, interior_h/4) to keep the center stable.
    Zoom1x,
    Zoom2x,
    /// Edge-strip nudge callbacks 004bdb93/004bdc03/004bdbcc/004bdc3c:
    /// one-frame velocity of `pan_step_base >> zoom`, suppressed when the
    /// resulting pan would cross the record-extent bounds.
    PanUp,
    PanLeft,
    PanDown,
    PanRight,
    /// Whole-map click 004bcffb - nearest record within dist² <= 0x300
    /// becomes the selection; a miss zeroes velocity for one tick.
    MapPick,
    /// Six ordnance cells 004bddae..004bddea (mouse-only, key 0xffff).
    OrdnanceDown(OrdnanceFamily),
    OrdnanceUp(OrdnanceFamily),
    /// EFAMS box 004bdec6 (key 'E') and Reset box 004bdf37 (key 'R').
    ToggleEfams,
    ResetLoadout,
    /// Loadout NEXT 004bd0dc - exports the EFAMS boundary and exits the
    /// modal loop; the host routes through the loading interstitial.
    LaunchLoadout,
}

const fn control(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    key: u8,
    enabled: bool,
    flash_arm: bool,
    action: PreflightAction,
) -> ControlRecord {
    ControlRecord {
        rect: input::HitRect::new(x0, y0, x1, y1),
        key,
        enabled,
        flash_arm,
        repeat: false,
        cursor: 0,
        action,
    }
}

/// The four 20-px map edge strips: oracle records carry +0x11 = 0x00
/// (held-refire, no press latch) and a direction-arrow cursor variant in
/// +0x12. Key is the matching arrow-key scancode in dword[4]'s low byte.
const fn strip(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    key: u8,
    cursor: u8,
    action: PreflightAction,
) -> ControlRecord {
    ControlRecord {
        rect: input::HitRect::new(x0, y0, x1, y1),
        key,
        enabled: true,
        flash_arm: false,
        repeat: true,
        cursor,
        action,
    }
}

/// Root table DAT_004b9db8 (dumped from WC3.exe): briefing page. The «/»
/// record buttons and 1X/2X ship disabled (dword[7] sign bit) on this page.
const BRIEFING_CONTROLS: [ControlRecord; 8] = [
    control(
        585,
        310,
        623,
        350,
        1,
        true,
        true,
        PreflightAction::ExitModal,
    ),
    control(
        585,
        388,
        623,
        428,
        28,
        true,
        true,
        PreflightAction::InstallMapPage,
    ),
    control(
        17,
        310,
        55,
        350,
        73,
        true,
        true,
        PreflightAction::PageBack,
    ),
    control(
        17,
        388,
        55,
        428,
        81,
        true,
        true,
        PreflightAction::PageForward,
    ),
    control(
        17,
        153,
        55,
        193,
        79,
        false,
        true,
        PreflightAction::SelectLast,
    ),
    control(
        17,
        231,
        55,
        271,
        71,
        false,
        true,
        PreflightAction::SelectFirst,
    ),
    control(
        585,
        153,
        621,
        193,
        u8::MAX,
        false,
        false,
        PreflightAction::Zoom1x,
    ),
    control(
        585,
        231,
        621,
        271,
        u8::MAX,
        false,
        false,
        PreflightAction::Zoom2x,
    ),
];

/// Map subpage table DAT_004b9efc: same chrome, records enabled, plus the
/// four 20-px edge strips inside the map rect, the whole-map pick record,
/// and the keyboard-only '1'/'2' zoom aliases on degenerate hit rects.
const MAP_CONTROLS: [ControlRecord; 15] = [
    control(
        585,
        310,
        623,
        350,
        1,
        true,
        true,
        PreflightAction::InstallBriefingPage,
    ),
    control(
        585,
        388,
        623,
        428,
        28,
        true,
        true,
        PreflightAction::InstallAircraftPage,
    ),
    control(
        17,
        310,
        55,
        350,
        73,
        true,
        true,
        PreflightAction::SelectPrev,
    ),
    control(
        17,
        388,
        55,
        428,
        81,
        true,
        true,
        PreflightAction::SelectNext,
    ),
    control(
        17,
        153,
        55,
        193,
        71,
        true,
        true,
        PreflightAction::SelectFirst,
    ),
    control(
        17,
        231,
        55,
        271,
        79,
        true,
        true,
        PreflightAction::SelectLast,
    ),
    control(
        585,
        153,
        621,
        193,
        74,
        true,
        false,
        PreflightAction::Zoom1x,
    ),
    control(
        585,
        231,
        621,
        271,
        78,
        true,
        false,
        PreflightAction::Zoom2x,
    ),
    // Edge strips: oracle aux dwords 0x10048/0x3004b/0x20050/0x4004d -
    // arrow key in the low byte, +0x11 = 0x00 (held-refire), +0x12 =
    // direction-arrow cursor variant (up 1, down 2, left 3, right 4).
    strip(80, 49, 556, 69, 72, 1, PreflightAction::PanUp),
    strip(80, 49, 100, 452, 75, 3, PreflightAction::PanLeft),
    strip(80, 432, 556, 452, 80, 2, PreflightAction::PanDown),
    strip(536, 49, 556, 452, 77, 4, PreflightAction::PanRight),
    // Whole-map pick: aux 0xffff - +0x11 = 0xff arms the press latch
    // (suppresses the auto-pan block for five ticks after a click).
    control(80, 49, 556, 452, u8::MAX, true, true, PreflightAction::MapPick),
    control(10, 10, 8, 8, 2, true, true, PreflightAction::Zoom1x),
    control(10, 10, 8, 8, 3, true, true, PreflightAction::Zoom2x),
];

/// Loadout subpage table DAT_004ba158: nav chrome plus six mouse-only
/// ordnance cells, the EFAMS ('E') and Reset ('R') boxes, and disabled
/// leftover records. The oracle flips the ± records' dword[7] sign with
/// hardpoint capacity - `record_enabled` evaluates it live.
const LOADOUT_CONTROLS: [ControlRecord; 16] = [
    control(
        585,
        310,
        623,
        350,
        1,
        true,
        true,
        PreflightAction::BackFromLoadout,
    ),
    control(
        585,
        388,
        623,
        428,
        28,
        true,
        true,
        PreflightAction::LaunchLoadout,
    ),
    control(
        17,
        310,
        55,
        350,
        73,
        false,
        true,
        PreflightAction::PageBack,
    ),
    control(
        17,
        388,
        55,
        428,
        81,
        false,
        true,
        PreflightAction::PageForward,
    ),
    control(
        106,
        386,
        140,
        405,
        u8::MAX,
        true,
        true,
        PreflightAction::OrdnanceDown(OrdnanceFamily::Hellfires),
    ),
    control(
        208,
        386,
        242,
        405,
        u8::MAX,
        true,
        true,
        PreflightAction::OrdnanceUp(OrdnanceFamily::Hellfires),
    ),
    control(
        253,
        386,
        287,
        405,
        u8::MAX,
        true,
        true,
        PreflightAction::OrdnanceDown(OrdnanceFamily::Stingers),
    ),
    control(
        355,
        386,
        389,
        405,
        u8::MAX,
        true,
        true,
        PreflightAction::OrdnanceUp(OrdnanceFamily::Stingers),
    ),
    control(
        400,
        386,
        434,
        405,
        u8::MAX,
        true,
        true,
        PreflightAction::OrdnanceDown(OrdnanceFamily::Rockets),
    ),
    control(
        502,
        386,
        536,
        405,
        u8::MAX,
        true,
        true,
        PreflightAction::OrdnanceUp(OrdnanceFamily::Rockets),
    ),
    control(
        400,
        424,
        536,
        443,
        19,
        true,
        true,
        PreflightAction::ResetLoadout,
    ),
    control(
        106,
        424,
        242,
        443,
        18,
        true,
        true,
        PreflightAction::ToggleEfams,
    ),
    control(
        17,
        153,
        55,
        193,
        u8::MAX,
        false,
        true,
        PreflightAction::SelectLast,
    ),
    control(
        17,
        231,
        55,
        271,
        u8::MAX,
        false,
        true,
        PreflightAction::SelectFirst,
    ),
    control(
        585,
        153,
        621,
        193,
        u8::MAX,
        false,
        false,
        PreflightAction::Zoom1x,
    ),
    control(
        585,
        231,
        621,
        271,
        u8::MAX,
        false,
        false,
        PreflightAction::Zoom2x,
    ),
];

/// Aircraft-list row hit rectangles in design space: x 100..290, thirteen
/// rows of 22 px pitch starting at y 120. Longer rosters scroll a window
/// of this size through the full list (see `aircraft_scroll`). Host
/// geometry - there is no oracle counterpart because the oracle has no
/// aircraft page.
pub(crate) const AIRCRAFT_ROW_COUNT: usize = 13;
pub(crate) const AIRCRAFT_ROW_X0: i32 = 100;
pub(crate) const AIRCRAFT_ROW_X1: i32 = 290;
pub(crate) const AIRCRAFT_ROW_Y0: i32 = 120;
pub(crate) const AIRCRAFT_ROW_PITCH: i32 = 22;

const fn aircraft_row(index: usize) -> ControlRecord {
    let y0 = AIRCRAFT_ROW_Y0 + index as i32 * AIRCRAFT_ROW_PITCH;
    control(
        AIRCRAFT_ROW_X0,
        y0,
        AIRCRAFT_ROW_X1,
        y0 + AIRCRAFT_ROW_PITCH - 1,
        u8::MAX,
        true,
        false,
        PreflightAction::AircraftPick(index as u8),
    )
}

/// Host-added aircraft-selection table: the shared nav chrome (BACK
/// returns to the map, NEXT continues toward the loadout) plus ▲/▼ list
/// navigation on the arrow-key scancodes - gamepad menu navigation arrives
/// as those same arrow edges - and one mouse-only record per list row.
const AIRCRAFT_CONTROLS: [ControlRecord; 17] = [
    control(
        585,
        310,
        623,
        350,
        1,
        true,
        true,
        PreflightAction::InstallMapPage,
    ),
    control(
        585,
        388,
        623,
        428,
        28,
        true,
        true,
        PreflightAction::InstallLoadoutOrLaunch,
    ),
    control(
        17,
        310,
        55,
        350,
        72,
        true,
        true,
        PreflightAction::AircraftSelectPrev,
    ),
    control(
        17,
        388,
        55,
        428,
        80,
        true,
        true,
        PreflightAction::AircraftSelectNext,
    ),
    aircraft_row(0),
    aircraft_row(1),
    aircraft_row(2),
    aircraft_row(3),
    aircraft_row(4),
    aircraft_row(5),
    aircraft_row(6),
    aircraft_row(7),
    aircraft_row(8),
    aircraft_row(9),
    aircraft_row(10),
    aircraft_row(11),
    aircraft_row(12),
];

/// IBM set-1 scancode for one physical key - the byte the oracle's key
/// table (DAT_004c23a0) leaves in DAT_004bc374. Arrow keys deliberately
/// share the numpad-8/4/2/6 bytes, Home/End/PgUp/PgDn the 7/1/9/3 bytes,
/// because the oracle records intend both physical sets.
fn oracle_scancode(key: Key) -> Option<u8> {
    Some(match key {
        Key::Escape => 1,
        Key::Digit1 => 2,
        Key::Digit2 => 3,
        Key::Digit3 => 4,
        Key::Digit4 => 5,
        Key::Digit5 => 6,
        Key::Digit6 => 7,
        Key::Digit7 => 8,
        Key::Digit8 => 9,
        Key::Digit9 => 10,
        Key::Digit0 => 11,
        Key::Minus => 12,
        Key::Equal => 13,
        Key::Backspace => 14,
        Key::Tab => 15,
        Key::KeyQ => 16,
        Key::KeyW => 17,
        Key::KeyE => 18,
        Key::KeyR => 19,
        Key::KeyT => 20,
        Key::KeyY => 21,
        Key::KeyU => 22,
        Key::KeyI => 23,
        Key::KeyO => 24,
        Key::KeyP => 25,
        Key::BracketLeft => 26,
        Key::BracketRight => 27,
        Key::Enter | Key::NumpadEnter => 28,
        Key::KeyA => 30,
        Key::KeyS => 31,
        Key::KeyD => 32,
        Key::KeyF => 33,
        Key::KeyG => 34,
        Key::KeyH => 35,
        Key::KeyJ => 36,
        Key::KeyK => 37,
        Key::KeyL => 38,
        Key::Semicolon => 39,
        Key::Quote => 40,
        Key::Backquote => 41,
        Key::Backslash => 43,
        Key::KeyZ => 44,
        Key::KeyX => 45,
        Key::KeyC => 46,
        Key::KeyV => 47,
        Key::KeyB => 48,
        Key::KeyN => 49,
        Key::KeyM => 50,
        Key::Comma => 51,
        Key::Period => 52,
        Key::Slash => 53,
        Key::NumpadMultiply => 55,
        Key::Space => 57,
        Key::F1 => 59,
        Key::F2 => 60,
        Key::F3 => 61,
        Key::F4 => 62,
        Key::F5 => 63,
        Key::F6 => 64,
        Key::F7 => 65,
        Key::F8 => 66,
        Key::F9 => 67,
        Key::F10 => 68,
        Key::Home | Key::Numpad7 => 71,
        Key::ArrowUp | Key::Numpad8 => 72,
        Key::PageUp | Key::Numpad9 => 73,
        Key::NumpadSubtract => 74,
        Key::ArrowLeft | Key::Numpad4 => 75,
        Key::Numpad5 => 76,
        Key::ArrowRight | Key::Numpad6 => 77,
        Key::NumpadAdd => 78,
        Key::End | Key::Numpad1 => 79,
        Key::ArrowDown | Key::Numpad2 => 80,
        Key::PageDown | Key::Numpad3 => 81,
        Key::Insert | Key::Numpad0 => 82,
        Key::Delete | Key::NumpadDecimal => 83,
        Key::F11 => 87,
        Key::F12 => 88,
        _ => return None,
    })
}

/// Live record lookup in the oracle's flat index space: `.JIM` waypoint
/// records occupy indices `0..n`, index `n` is the nine-byte sentinel
/// stride, and objective records continue at `n + 1`.
fn jim_record_at_index(jim: &JimFile, index: usize) -> Option<&cg_mission::JimRecord> {
    let waypoints = jim.waypoint_records.len();
    if index < waypoints {
        Some(&jim.waypoint_records[index])
    } else if index == waypoints {
        None
    } else {
        jim.objective_records.get(index - waypoints - 1)
    }
}

/// Maximum selectable record index (DAT_004bc240): the last live index in
/// the flat space. With no objective group the sentinel index is not
/// reachable - the count sits at the last waypoint record.
fn jim_index_max(jim: &JimFile) -> usize {
    let waypoints = jim.waypoint_records.len();
    if jim.objective_records.is_empty() {
        waypoints.saturating_sub(1)
    } else {
        waypoints + jim.objective_records.len()
    }
}

/// Live records in oracle dispatch order - first group, then the post-
/// sentinel objective group, indices sharing the sentinel's stride.
fn jim_indexed_records(jim: &JimFile) -> impl Iterator<Item = (usize, &cg_mission::JimRecord)> {
    let waypoints = jim.waypoint_records.len();
    jim.waypoint_records.iter().enumerate().chain(
        jim.objective_records
            .iter()
            .enumerate()
            .map(move |(objective_index, record)| (waypoints + 1 + objective_index, record)),
    )
}

/// Map-pan parameters byte-verified from the oracle: the nudge base
/// `DAT_004bc24c` is `screen_w / 0x28` = 16 at the menus 640×480 mode,
/// halved at 2X zoom; the bounds are the min/max record coordinates minus
/// the 200 px panel-activate clip half-extent (init lines 370–375 of the
/// 004bc380 decompile); the recenter divisor `0x1e >> zoom` (30 at 1X,
/// 15 at 2X) is the countdown the modal feeds per redraw frame.
const MAP_PAN_STEP_BASE: i32 = 16;
const MAP_PAN_BOUND_HALF: i32 = 200;
const MAP_RECENTER_DIVISOR: i32 = 30;
/// Map clip dimensions at 640×480 - (80,49)-(556,452) - whose halved
/// extents the recenter targets (`clip/2 >> zoom`).
const MAP_VIEW_HALF_W: i32 = 238;
const MAP_VIEW_HALF_H: i32 = 201;
/// Nearest-record pick radius² (004bd0a0: `cmp 0x300`).
const MAP_PICK_LIMIT: i64 = 768;
/// Zoom-toggle pan delta: interior extent quartered (bc260 run-table
/// length >> 2 and row count >> 2 at the 476×403 clip).
const MAP_ZOOM_SHIFT_X: i32 = 119;
const MAP_ZOOM_SHIFT_Y: i32 = 100;

/// Oracle map-pan offset for the selected waypoint record. `.JIM` marker
/// coordinates use the terrain's normalized 4096×4096 map lattice, not
/// pixels in the overview PCX - retail C1M1 evidence makes the distinction
/// unambiguous: marker coordinates reach 2912 while `c1m1_c.pcx` is
/// 1024×1024. The oracle loader multiplies record coordinates by its
/// resolution scale - `DAT_004bc250 = (screen_w << 16) / 0x280`, exactly
/// 1.0 at the menus 640×480 mode - so pan space consumes them raw. The
/// init path
/// (`004bde50`) recenters the pan on the selected record through the
/// panel-activate clip `004bdcc7` - fixed-point rect (119,52)-(519,452) at
/// 640×480 - as `pan = rec + clip_origin − (clip_origin + clip_far) / 2`,
/// which collapses to `rec − 200` per axis. Verified against the oracle
/// framebuffer: C1M1 record 0 (2912,1745) pans to (2712,1545), giving the
/// captured wrap origin (151,7) once the edge-run counts are subtracted.
fn map_pan_offset(record: &cg_mission::JimRecord) -> (i32, i32) {
    (i32::from(record.x) - 200, i32::from(record.y) - 200)
}

/// Overview-map viewport blit - `004be0bc` over the run table `004bde50`
/// derives from the CC_SCRN5 backdrop.
///
/// The oracle finds the map window by scanning the art's key-colored
/// interior (design index 18): `bc27c` counts matching rows above the clip
/// origin at column `x0+9`, `bc278` counts key pixels left of `x0` on row
/// `y0+8`, and `bc288` extends the bottom by do-while matches at `x0+9`.
/// Each of the `bc288` per-row entries then holds (key-run offset, key-run
/// length) measured from the left edge, and the blit repaints that span
/// from the 512² plane at `(pan − edge_run) mod 512` with a single mod-512
/// column wrap per row.
fn blit_map_viewport(out: &mut [u8], art: &MapArt, plane: &[u8], pan_x: i32, pan_y: i32, zoom: u8) {
    const PITCH: usize = 640;
    const PLANE_EDGE: i32 = 512;
    // Oracle map clip `004bda67` at the menus 640×480 mode: fixed-point
    // (w·0x2000, h·0x1a22, w·0xde66, h·0xf111), each `(…+0x8000)>>16`.
    let (x0, y0, y1) = (80i32, 49i32, 452i32);
    let art_px = |x: i32, y: i32| -> u8 {
        art.pixels
            .get(y as usize * PITCH + x as usize)
            .copied()
            .unwrap_or(0)
    };
    let key = art_px(x0, y0);
    // bc27c: rows above y0 where column x0+9 equals the byte at (x0+8, y0).
    let above_reference = art_px(x0 + 8, y0);
    let mut above = 0i32;
    while art_px(x0 + 9, y0 - 1 - above) == above_reference {
        above += 1;
    }
    // bc278: consecutive key pixels left of x0 on row y0+8.
    let mut left = 0i32;
    while art_px(x0 - 1 - left, y0 + 8) == key {
        left += 1;
    }
    let top = y0 - above;
    let left_edge = x0 - left;
    // bc288: (y1−y0)−1, then one do-while advance per match at column x0+9.
    // The oracle reuses the up-scan cursor - which rests on the first
    // FAILING row, `y0−1−above` - shifted down by (y1−y0) rows, so the
    // reference byte sits at (x0+9, y1−1−above) and checks start one row
    // below it. The final failing row is counted too, matching the
    // oracle's increment-before-test order.
    let bottom_reference = art_px(x0 + 9, y1 - 1 - above);
    let mut rows = (y1 - y0) - 1;
    let mut scan_y = y1 - above;
    loop {
        rows += 1;
        if art_px(x0 + 9, scan_y) != bottom_reference {
            break;
        }
        scan_y += 1;
    }
    let source_x = (pan_x - left).rem_euclid(PLANE_EDGE);
    let source_y = (pan_y - above).rem_euclid(PLANE_EDGE);
    for row in 0..rows {
        let row_y = top + row;
        if row_y < 0 || row_y >= 480 {
            continue;
        }
        // Run entry: from the left edge, skip non-key (offset) then count
        // key (length). The oracle scans the flat art buffer, so a row
        // without a key pixel would run the offset into later rows.
        let mut cursor = row_y as usize * PITCH + left_edge as usize;
        let mut key_offset = 0i32;
        while cursor < art.pixels.len() && art.pixels[cursor] != key {
            cursor += 1;
            key_offset += 1;
        }
        let mut run_length = 0usize;
        while cursor < art.pixels.len() && art.pixels[cursor] == key {
            cursor += 1;
            run_length += 1;
        }
        if run_length == 0 {
            continue;
        }
        let mut dest = row_y as usize * PITCH + (left_edge + key_offset) as usize;
        let src_row = (source_y + (row >> zoom)).rem_euclid(PLANE_EDGE) as usize;
        if zoom == 0 {
            let mut src_x = (source_x + key_offset).rem_euclid(PLANE_EDGE) as usize;
            let mut remaining = run_length;
            while remaining > 0 && dest < out.len() {
                let take = remaining
                    .min(PLANE_EDGE as usize - src_x)
                    .min(out.len() - dest);
                out[dest..dest + take]
                    .copy_from_slice(&plane[src_row * 512 + src_x..src_row * 512 + src_x + take]);
                dest += take;
                src_x = (src_x + take) % 512;
                remaining -= take;
            }
        } else {
            // 2X zoom halves the world span under each screen pixel: the
            // oracle shifts the pan-space coordinate right by the zoom
            // byte, so source advances once per doubled destination pair.
            for span_index in 0..run_length as i32 {
                if dest + span_index as usize >= out.len() {
                    break;
                }
                let src_x =
                    (source_x + ((key_offset + span_index) >> zoom)).rem_euclid(PLANE_EDGE) as usize;
                out[dest + span_index as usize] = plane[src_row * 512 + src_x];
            }
        }
    }
}

/// Oracle map clip in framebuffer coordinates - the FONTMGR paint clip the
/// overlay (route polyline, markers, caption) resolves against.
const MAP_CLIP: (i32, i32, i32, i32) = (80, 49, 555, 451);

/// Loadout COM3_LDN paint - oracle redraw `004bd65a` blit A: a plain
/// same-coords copy of the negotiated-remap artwork rectangle
/// (80,49)-(556,452) through `00451b0c`. The fixed-point clip is
/// `(w·0x2000, h·0x1a22, w·0xde66, h·0xf111)` each `(…+0x8000)>>16` at the
/// menus 640×480 mode - no masking, no plane wrap.
fn blit_loadout_plane(out: &mut [u8], art: &MapArt) {
    const PITCH: usize = 640;
    const RECT: (usize, usize, usize, usize) = (80, 49, 476, 403);
    let (rect_x, rect_y, rect_width, rect_height) = RECT;
    if art.pixels.len() < PITCH * 480 || out.len() < PITCH * 480 {
        return;
    }
    for row in 0..rect_height {
        let offset = (rect_y + row) * PITCH + rect_x;
        out[offset..offset + rect_width]
            .copy_from_slice(&art.pixels[offset..offset + rect_width]);
    }
}

/// Plain rect copy out of a 640-wide sheet - oracle `00451b0c`: every
/// source pixel lands on the destination verbatim, key color included.
fn blit_sheet_plain(
    out: &mut [u8],
    width: usize,
    height: usize,
    art: &MapArt,
    source_x: i32,
    source_y: i32,
    dest_x: i32,
    dest_y: i32,
    copy_width: i32,
    copy_height: i32,
) {
    for row_offset in 0..copy_height {
        let src_y = source_y + row_offset;
        let dst_y = dest_y + row_offset;
        if src_y < 0 || src_y >= art.height as i32 || dst_y < 0 || dst_y >= height as i32 {
            continue;
        }
        for col_offset in 0..copy_width {
            let src_x = source_x + col_offset;
            let dst_x = dest_x + col_offset;
            if src_x < 0 || src_x >= art.width as i32 || dst_x < 0 || dst_x >= width as i32 {
                continue;
            }
            out[dst_y as usize * width + dst_x as usize] =
                art.pixels[src_y as usize * art.width + src_x as usize];
        }
    }
}

/// Index-keyed rect copy out of a 640-wide sheet (BUTTNS): every source
/// pixel equal to `key` leaves the destination untouched - oracle
/// `004be005` keys on palette index zero, the negotiated transparency key.
fn blit_sheet_keyed(
    out: &mut [u8],
    width: usize,
    height: usize,
    art: &MapArt,
    source_x: i32,
    source_y: i32,
    dest_x: i32,
    dest_y: i32,
    copy_width: i32,
    copy_height: i32,
    key: u8,
) {
    for row_offset in 0..copy_height {
        let src_y = source_y + row_offset;
        let dst_y = dest_y + row_offset;
        if src_y < 0 || src_y >= art.height as i32 || dst_y < 0 || dst_y >= height as i32 {
            continue;
        }
        for col_offset in 0..copy_width {
            let src_x = source_x + col_offset;
            let dst_x = dest_x + col_offset;
            if src_x < 0 || src_x >= art.width as i32 || dst_x < 0 || dst_x >= width as i32 {
                continue;
            }
            let source_pixel = art.pixels[src_y as usize * art.width + src_x as usize];
            if source_pixel != key {
                out[dst_y as usize * width + dst_x as usize] = source_pixel;
            }
        }
    }
}

/// One-pixel rectangle outline - the loadout screen's box borders resolve
/// to palette 112 in the negotiated preflight palette.
fn stroke_rect(out: &mut [u8], width: usize, rect: (i32, i32, i32, i32), color: u8) {
    let (x0, y0, x1, y1) = rect;
    for x in x0..=x1 {
        for y in [y0, y1] {
            if x >= 0
                && y >= 0
                && (x as usize) < width
                && (y as usize) * width + (x as usize) < out.len()
            {
                out[y as usize * width + x as usize] = color;
            }
        }
    }
    for y in y0..=y1 {
        for x in [x0, x1] {
            if x >= 0
                && y >= 0
                && (x as usize) < width
                && (y as usize) * width + (x as usize) < out.len()
            {
                out[y as usize * width + x as usize] = color;
            }
        }
    }
}

/// `DAT_004be3e6` loadout label table: (font bank, center x, FONTMGR pen y,
/// `|.|g`-style centered green text).
const LOADOUT_LABELS: [(usize, i32, i32, &str); 5] = [
    (6, 174, 364, "Hellfires"),
    (6, 322, 364, "Stingers"),
    (6, 468, 364, "Rockets"),
    (6, 174, 427, "Efams"),
    (6, 468, 427, "Reset"),
];
/// Green one-pixel box borders the loadout rows draw around the family
/// labels, the count cells, and the EFAMS/RESET button rects (control
/// records `0x4ba2e8`/`0x4ba310`).
const LOADOUT_LABEL_BOXES: [(i32, i32, i32, i32); 3] = [
    (106, 361, 242, 380),
    (253, 361, 389, 380),
    (400, 361, 536, 380),
];
const LOADOUT_COUNT_BOXES: [(i32, i32, i32, i32); 3] = [
    (147, 386, 202, 405),
    (294, 386, 349, 405),
    (441, 386, 496, 405),
];
/// FONTMGR pen-x for the three count strings - oracle `004bd65a` text
/// positions `(w·0x4533, w·0x8066, w·0xbc00) each (…+0x8000)>>16` at the
/// 640-px mode: the strings center on these x, not their boxes' centers.
const LOADOUT_COUNT_PEN_X: [i32; 3] = [173, 321, 470];
const LOADOUT_EFAMS_BOX: (i32, i32, i32, i32) = (106, 424, 242, 443);
const LOADOUT_RESET_BOX: (i32, i32, i32, i32) = (400, 424, 536, 443);
const LOADOUT_BOX_COLOR: u8 = 112;
/// `−`/`+` cell draw offsets from the `0x4ba1f8`+ control records (fields
/// 8/9) and their BUTTNS source cells (fields 6/7 + `004bd510` sign
/// variants): `−` column 0 row 272, `+` column 38 row 312 in the captured
/// enable state - both 38×40 plain copies at pen row 382.
const LOADOUT_MINUS_DST: [i32; 3] = [105, 252, 399];
const LOADOUT_PLUS_DST: [i32; 3] = [205, 352, 500];
const LOADOUT_CELL_DST_Y: i32 = 382;
const LOADOUT_MINUS_CELL_SRC_Y: i32 = 272;
const LOADOUT_PLUS_CELL_SRC_Y: i32 = 312;
/// Front-view armed Comanche blit - oracle `004bd65a` blit B, drawn only
/// while EFAMS is fitted (the `004ba43c` boundary's sign bit skips the
/// whole band): fixed-point `(w·0x3599, h·0x6eee, w·0xc933, h·0x8ddd)`
/// → src/dst rect (134,208,369,58), a plain `00451b0c` copy.
const LOADOUT_BAND: (i32, i32, i32, i32) = (134, 208, 369, 58);
/// Per-hardpoint ordnance sprite tiles inside the BUTTNS icon strip - a
/// 24×23 index-0-keyed tile (oracle `004be005` dimensions from
/// `004ba4c0`/`004ba4c4`) anchored at the hardpoint record's (x,y). The
/// strip holds two side variants per family: the redraw's record loop
/// (`004bd783`) reads `src = pair_table[field0 + field1]` where the slot
/// record's variant bit resolves even/left slots to column 0 and
/// odd/right slots to column 24 (`004ba4c8` pairs 0/1 Hellfire, 2/3
/// Stinger, 4/5 Rocket rows 201/249/223). Stinger and Rocket columns are
/// pixel-identical; only the Hellfire row differs - its left variant
/// carries an index-1 column at offsets 0–2 that draws the band's green
/// where the armed artwork is clipped.
fn loadout_sprite_src_x(slot: usize) -> i32 {
    (slot as i32 & 1) * 24
}
fn loadout_sprite_row(family: OrdnanceFamily) -> i32 {
    match family {
        OrdnanceFamily::Hellfires => 201,
        OrdnanceFamily::Stingers => 249,
        OrdnanceFamily::Rockets => 223,
    }
}

/// FONTMGR bank slots the map overlay resolves at the menus 640×480 mode:
/// HELV24 for the class-indexed marker glyphs, HUD24 for the waypoint
/// caption.
const MARKER_FONT_BANK: usize = 2;
const CAPTION_FONT_BANK: usize = 7;
/// Route polyline / caption pen - the runtime-resolved `DAT_004181b4`
/// palette byte (the bright-white scheme entry; 165 in the C1M1 negotiated
/// preflight palette, but not a fixed index across palettes).

/// Marker pens are the runtime FONTMGR ramp records (`menu_text_ramps`):
/// the redraw loop `004bcf31`/`004bcf85` draws EVERY record's class glyph
/// through the `|l|d` dim pen of the template string at `DAT_004bc322`;
/// the selected-record pass `004bd2a8` then rewrites the template to
/// `|l|r` and redraws only the selected record's glyph in red -
/// selection, not the class byte, decides the color. The oracle builds
/// those records at runtime through `standard_color_ramps_build` 0041b86b,
/// resolving every intensity step against the active palette with the
/// `00417740` matcher, so the markers hold their gray/red shading no
/// matter which palette a mission negotiates. Intensity zero is
/// transparent like every FONTMGR glyph draw.

/// Record position in framebuffer space: `clip + ((rec − pan) << zoom)` -
/// the zoom byte doubles the world-to-pixel span at 2X exactly like the
/// oracle's `>> cl` pick transform run in reverse.
fn map_record_position(
    record: &cg_mission::JimRecord,
    pan_x: i32,
    pan_y: i32,
    zoom: u8,
) -> (i32, i32) {
    (
        ((i32::from(record.x) - pan_x) << zoom) + MAP_CLIP.0,
        ((i32::from(record.y) - pan_y) << zoom) + MAP_CLIP.1,
    )
}

/// Clip a route leg to the map window (Cohen–Sutherland, truncating
/// intersection arithmetic like the oracle's integer clip). The oracle's
/// rec1→rec2 leg clips `(34,441)` to `(80,402)`, which changes the
/// rasterized slope to 85/104 - pixel-verified against the capture.
fn clip_route_segment(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
) -> Option<(i32, i32, i32, i32)> {
    let (clip_x0, clip_y0, clip_x1, clip_y1) = MAP_CLIP;
    let code = |x: i32, y: i32| -> u8 {
        let mut outcode = 0;
        if x < clip_x0 {
            outcode |= 1;
        } else if x > clip_x1 {
            outcode |= 2;
        }
        if y < clip_y0 {
            outcode |= 4;
        } else if y > clip_y1 {
            outcode |= 8;
        }
        outcode
    };
    let (mut start_x, mut start_y, mut end_x, mut end_y) = (x0, y0, x1, y1);
    let mut start_code = code(start_x, start_y);
    let mut end_code = code(end_x, end_y);
    loop {
        if start_code | end_code == 0 {
            return Some((start_x, start_y, end_x, end_y));
        }
        if start_code & end_code != 0 {
            return None;
        }
        let current_code = if start_code != 0 {
            start_code
        } else {
            end_code
        };
        let (x, y) = if current_code & 8 != 0 {
            (
                start_x + (end_x - start_x) * (clip_y1 - start_y) / (end_y - start_y),
                clip_y1,
            )
        } else if current_code & 4 != 0 {
            (
                start_x + (end_x - start_x) * (clip_y0 - start_y) / (end_y - start_y),
                clip_y0,
            )
        } else if current_code & 2 != 0 {
            (
                clip_x1,
                start_y + (end_y - start_y) * (clip_x1 - start_x) / (end_x - start_x),
            )
        } else {
            (
                clip_x0,
                start_y + (end_y - start_y) * (clip_x0 - start_x) / (end_x - start_x),
            )
        };
        if start_code != 0 {
            start_x = x;
            start_y = y;
            start_code = code(start_x, start_y);
        } else {
            end_x = x;
            end_y = y;
            end_code = code(end_x, end_y);
        }
    }
}

/// One route leg - the oracle's slope walk: step the dominant axis one
/// pixel at a time, the minor axis at `floor((2·k·dmin + dmax − 1) /
/// (2·dmax))` (round-half-down). Verified pixel-for-pixel against the
/// oracle capture's rec0→rec1 and rec1→rec2 legs.
fn draw_map_route_segment(out: &mut [u8], x0: i32, y0: i32, x1: i32, y1: i32, pen: u8) {
    let (clip_x0, _, clip_x1, clip_y1) = MAP_CLIP;
    let Some((x0, y0, x1, y1)) = clip_route_segment(x0, y0, x1, y1) else {
        return;
    };
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut put = |x: i32, y: i32| {
        if x >= clip_x0 && x <= clip_x1 && y >= MAP_CLIP.1 && y <= clip_y1 {
            let pixel_index = y as usize * 640 + x as usize;
            if pixel_index < out.len() {
                out[pixel_index] = pen;
            }
        }
    };
    if dx.abs() >= dy.abs() {
        let steps = dx.abs() as i64;
        if steps == 0 {
            put(x0, y0);
            return;
        }
        for step_index in 0..=steps {
            let x = x0 + (step_index as i32) * dx.signum();
            let y = y0
                + ((2 * step_index * i64::from(dy) + steps - 1) / (2 * steps)) as i32;
            put(x, y);
        }
    } else {
        let steps = dy.abs() as i64;
        for step_index in 0..=steps {
            let y = y0 + (step_index as i32) * dy.signum();
            let x = x0
                + ((2 * step_index * i64::from(dx) + steps - 1) / (2 * steps)) as i32;
            put(x, y);
        }
    }
}

/// The waypoint route polyline: legs between consecutive `.JIM` waypoint
/// records in record order, drawn beneath the markers in the route color.
fn draw_map_route(out: &mut [u8], jim: &JimFile, pan_x: i32, pan_y: i32, zoom: u8, pen: u8) {
    let mut points = jim
        .waypoint_records
        .iter()
        .map(|record| map_record_position(record, pan_x, pan_y, zoom));
    if let Some(mut from) = points.next() {
        for to in points {
            draw_map_route_segment(out, from.0, from.1, to.0, to.1, pen);
            from = to;
        }
    }
}

/// One marker: the record's class byte is the HELV24 glyph code, drawn at
/// `pos − (glyph_width/2, cell_height/2)` through the caller's pen ramp -
/// the `|d` dim ramp in the all-records loop, the `|r` red ramp in the
/// selected-record redraw - clipped to the paint clip like every FONTMGR
/// draw.
fn draw_map_marker(
    out: &mut [u8],
    font: &FntFont,
    record: &cg_mission::JimRecord,
    pan_x: i32,
    pan_y: i32,
    zoom: u8,
    ramp: &[u8],
) {
    let Some(glyph) = font.glyph(record.class) else {
        return;
    };
    let (pos_x, pos_y) = map_record_position(record, pan_x, pan_y, zoom);
    let pen_x = pos_x - i32::from(glyph.width) / 2;
    let pen_y = pos_y - i32::from(font.cell_height) / 2;
    let (clip_x0, clip_y0, clip_x1, clip_y1) = MAP_CLIP;
    for row in 0..i32::from(glyph.rows) {
        let y = pen_y + i32::from(glyph.y_offset) + row;
        if y < clip_y0 || y > clip_y1 {
            continue;
        }
        for column in 0..i32::from(glyph.width) {
            let intensity = glyph.pixel(column as usize, row as usize);
            if intensity == 0 {
                continue;
            }
            let x = pen_x + column;
            if x < clip_x0 || x > clip_x1 {
                continue;
            }
            out[y as usize * 640 + x as usize] = ramp[(intensity & 15) as usize];
        }
    }
}

/// The selected waypoint's caption: HUD24 text centered on the clip's
/// horizontal center just above its bottom edge - `pen = ((x0+x1)/2,
/// y1 − cell_height)` - drawn twice per `FUN_004bd2a8`: index-0 shadow
/// pass, then the route-colored pass one pixel up and left.
fn draw_map_caption(out: &mut [u8], font: &FntFont, caption: &str, color_pen: u8) {
    let width = (byte_chars(caption)
        .map(|byte| font.advance_width(byte))
        .sum::<i32>()
        - i32::from(font.horizontal_spacing))
    .max(0);
    let (clip_x0, _, clip_x1, clip_y1) = MAP_CLIP;
    let cell_height = i32::from(font.cell_height);
    // Shadow pass first (index 0), then the color pass at (−1,−1).
    for (dx, dy, pen) in [(0i32, 0i32, 0u8), (-1, -1, color_pen)] {
        let mut x = (clip_x0 + clip_x1 + 2) / 2 - width / 2 + dx;
        let pen_y = clip_y1 + 1 - cell_height + dy;
        for byte in byte_chars(caption) {
            if let Some(glyph) = font.glyph(byte) {
                for row in 0..i32::from(glyph.rows) {
                    let y = pen_y + i32::from(glyph.y_offset) + row;
                    if !(0..480).contains(&y) {
                        continue;
                    }
                    for column in 0..i32::from(glyph.width) {
                        if glyph.pixel(column as usize, row as usize) == 0 {
                            continue;
                        }
                        let glyph_x = x + column;
                        if (0..640).contains(&glyph_x) {
                            out[y as usize * 640 + glyph_x as usize] = pen;
                        }
                    }
                }
            }
            x += font.advance_width(byte);
        }
    }
}

/// Menu chrome primitives resolved against the menu palette once at
/// startup: the oracle scheme colors (nearest-matched) and the brightness
/// translation table the boxed frame interior consumes.
pub struct MenuChrome {
    pub colors: MenuColors,
    pub darken: Box<[u8; 256]>,
    /// Software-cursor pen - DAT_004181b4, the resolved bright-white scheme
    /// byte. Cursor initialization at 004bcaa4 rewrites the sprite color
    /// planes with that byte, replacing the static 0xaa placeholder.
    pub cursor_pen: u8,
}

impl MenuChrome {
    /// `palette` is the committed working palette (slot 255 forced white)
    /// whose RGBs feed the translation-table sources; `matcher` is the
    /// oracle match table built over the pre-force palette - the same
    /// table `negotiate_menu_palette` used for the artwork remaps.
    pub fn new(palette: &[[u8; 3]; 256], matcher: &frontend_visuals::MenuPaletteMatcher) -> Self {
        // The oracle frontend runs the alternate color scheme - captured
        // working palettes carry the alt-only triples and none of the
        // default-only ones.
        let colors = MenuColors::resolve_alt_menu(matcher);
        let darken =
            frontend_visuals::build_dim_table_nearest(palette, &|rgb| matcher.nearest(rgb), 128);
        let cursor_pen = colors.indices[frontend_visuals::scheme_entry::WHITE_BRIGHT];
        Self {
            colors,
            darken,
            cursor_pen,
        }
    }
}

/// The preflight screen sequence state machine. Owns presentation state
/// only; the mutable ordnance model stays in `PreflightMission::loadout`
/// so the launch path reads adjusted stores exactly as before.
pub struct PreflightFlow {
    pub page: PreflightPage,
    /// Briefing page index into the oracle's page-top stack - there is no
    /// precomputed page list; each PageForward pushes the current top and
    /// PageBack pops it (DAT_004bc2c0 stack, DAT_004bc2bc depth).
    pub briefing_page: usize,
    /// DAT_004bc321 - the overflow byte the last briefing redraw left
    /// behind. The PageForward callback (004bda1b) fires only while it is
    /// set, so paging stops exactly when the rendered page runs out of
    /// text. Written by `render_briefing`, read by `fire`.
    briefing_overflow_flag: Cell<bool>,
    pub loading_ticks: u32,
    /// DAT_004bc36e - overview-map zoom byte (0 = 1X, 1 = 2X).
    pub map_zoom: u8,
    /// DAT_004bc234/004bc238 - selected `.JIM` record index in the flat
    /// space that counts the sentinel stride.
    pub map_selected: usize,
    /// DAT_004bc220/004bc224 - world-coordinate pan origin.
    pub map_pan: (i32, i32),
    /// DAT_004bc280/004bc284 per-tick pan velocity.
    map_vel: (i32, i32),
    /// DAT_004bc320 countdown frames the velocity stays applied.
    map_pan_ticks: u8,
    /// Host-side `[menu] map_free_pan` deviation from the oracle: when
    /// set, the idle redraw does not re-aim the pan at the selected
    /// record, so edge-strip/key/stick pans hold their position until a
    /// selection change re-aims them.
    pub free_pan: bool,
    /// Pan origin initialized once at first map-page activation.
    map_pan_inited: bool,
    /// DAT_004bc2a0-style 5-tick press highlight: the flashed record's
    /// index within its control table.
    pub press_flash: Option<u8>,
    press_flash_ticks: u8,
    /// DAT_004b86b2 - previous-tick held-button tracker the dispatch's
    /// edge mask derives from; the edge strips' +0x11 byte ANDs it to 0
    /// on every hit so their callback refires while the button is held.
    mouse_buttons_prev: u8,
    /// DAT_004b86ad sprite variant selected by `ui_mouse_hit_test` from
    /// the hovered record's +0x12 byte; drawn at the end of the redraw.
    pub cursor_variant: u8,
    /// Scaled cursor coordinates (DAT_004b86a5/004b86a9) - the pointer's
    /// position in design space, `None` outside the hit-test window.
    pub cursor_pos: Option<(i32, i32)>,
    /// `.INF` `>TEXT` mission-loading lines, pipe escapes preserved.
    pub loading_text: Vec<String>,
    /// Static CMOFLUF2 mission-loading splash backdrop, already remapped
    /// into the loading screen's palette index space at 640×480. `None`
    /// falls back to the bare screen-art composite (headless captures and
    /// missing frontend assets).
    pub loading_backdrop: Option<Vec<u8>>,
    /// Whether completion routes through the mission-loading interstitial.
    /// Ordinary launches keep the oracle splash/countdown; the multiplayer
    /// lobby's loadout editor disables it because completion publishes the
    /// selection and returns to the lobby rather than building a mission.
    pub loading_interstitial: bool,
    /// Raw `.ORD` briefing text with FONTMGR escapes, rendered by the
    /// oracle text-box layout rather than the pre-paginated pages.
    pub briefing_text: String,
    pub map_art: Option<MapArt>,
    /// CC_SCRN5.PCX cockpit-button screen backdrop, remapped at the
    /// native 640×480 frontend geometry.
    pub screen_art: Option<MapArt>,
    /// COM3_LDN.PCX loadout screen backdrop, remapped likewise.
    pub loadout_art: Option<MapArt>,
    /// BUTTNS.PCX shared button strip, remapped likewise. The oracle
    /// control records blit 38×40 tiles out of its top-left
    /// 10-slot × 3-variant grid; text labels are FONTMGR-drawn over the
    /// blank faces.
    pub buttons_art: Option<MapArt>,
    /// Host aircraft page: display names in registry order. The selection
    /// index is the preflight's working copy of the configured aircraft;
    /// the app shell observes it and persists changes.
    pub aircraft_rows: Vec<String>,
    pub aircraft_index: usize,
    /// First registry row of the visible list window. The roster outgrew
    /// the thirteen on-screen rows when the driveable ground vehicles
    /// joined, so the window follows the selection: keyboard/gamepad
    /// navigation scrolls it one row at a time at the edges, and mouse
    /// picks resolve through the offset.
    pub aircraft_scroll: usize,
    /// False when aircraft selection is forbidden - the page installs
    /// straight through to the oracle loadout chain exactly like a
    /// single-aircraft registry.
    pub aircraft_enabled: bool,
    /// Rendered portrait of the selected airframe in the menu palette,
    /// refreshed by the app shell when the selection changes.
    pub aircraft_preview: Option<MapArt>,
    /// Front-on render of the selected airframe for the loadout band -
    /// the host replacement for the oracle's static armed-Comanche
    /// artwork, invalidated alongside the selection portrait.
    pub loadout_band: Option<MapArt>,
    /// True when the selected platform's Hellfires ammunition lane is a
    /// beam-riding ground ATGM rather than helicopter laser Hellfires.
    pub loadout_atgm: bool,
}

impl PreflightFlow {
    pub fn new(ord: Option<&OrdFile>, loading_text: Vec<String>, map_art: Option<MapArt>) -> Self {
        let briefing_text = ord
            .map(|ord| ord.briefing.clone())
            .unwrap_or_else(|| "|wBRIEFING UNAVAILABLE".to_string());
        Self {
            page: PreflightPage::Briefing,
            briefing_page: 0,
            briefing_overflow_flag: Cell::new(false),
            loading_ticks: 0,
            map_zoom: 0,
            map_selected: 0,
            map_pan: (0, 0),
            map_vel: (0, 0),
            map_pan_ticks: 0,
            free_pan: false,
            map_pan_inited: false,
            press_flash: None,
            press_flash_ticks: 0,
            mouse_buttons_prev: 0,
            cursor_variant: 0,
            cursor_pos: None,
            loading_text,
            loading_backdrop: None,
            loading_interstitial: true,
            briefing_text,
            map_art,
            screen_art: None,
            loadout_art: None,
            buttons_art: None,
            aircraft_rows: Vec::new(),
            aircraft_index: 0,
            aircraft_scroll: 0,
            aircraft_enabled: true,
            aircraft_preview: None,
            loadout_band: None,
            loadout_atgm: false,
        }
    }

    /// Move the aircraft selection, invalidating the dependent renders
    /// and scrolling the visible list window just enough to keep the
    /// selection inside it. Wrap-around navigation lands the window at
    /// the corresponding extreme.
    fn set_aircraft_index(&mut self, next: usize) {
        if next == self.aircraft_index {
            return;
        }
        self.aircraft_index = next;
        self.aircraft_preview = None;
        self.loadout_band = None;
        self.scroll_aircraft_selection_into_view();
    }

    /// Scroll the list window just enough for the current selection to
    /// be visible. Entry-time restoration sets `aircraft_index` directly
    /// from the persisted selection, which can sit below the initial
    /// window on a long roster.
    pub fn scroll_aircraft_selection_into_view(&mut self) {
        if self.aircraft_index < self.aircraft_scroll {
            self.aircraft_scroll = self.aircraft_index;
        } else if self.aircraft_index >= self.aircraft_scroll + AIRCRAFT_ROW_COUNT {
            self.aircraft_scroll = self.aircraft_index + 1 - AIRCRAFT_ROW_COUNT;
        }
    }

    /// Feed one input frame through the oracle's control-record dispatch
    /// (`loadout_input_dispatch` 004bd1b0): the mouse press edge hit-tests
    /// the active page's records first, then queued key bytes match the
    /// records' scancode words. `loadout`/`jim` are `None` when the
    /// mission assets failed to load - navigation still works, and the
    /// ordnance records stay in their disabled state.
    pub fn update(
        &mut self,
        loadout: Option<&mut LoadoutState>,
        jim: Option<&JimFile>,
        input: &InputState,
        mouse: &MouseState,
    ) -> PreflightOutcome {
        self.decay_press_flash();
        let mut loadout = loadout;
        let outcome = match self.page {
            PreflightPage::Briefing => {
                self.dispatch(&BRIEFING_CONTROLS, &mut loadout, jim, input, mouse)
            }
            PreflightPage::Map => self.dispatch(&MAP_CONTROLS, &mut loadout, jim, input, mouse),
            PreflightPage::Aircraft => {
                self.dispatch(&AIRCRAFT_CONTROLS, &mut loadout, jim, input, mouse)
            }
            PreflightPage::Loadout => {
                self.dispatch(&LOADOUT_CONTROLS, &mut loadout, jim, input, mouse)
            }
            PreflightPage::Loading => {
                self.loading_ticks += 1;
                if self.loading_ticks >= LOADING_TICKS {
                    // Rewind to the loadout screen behind the launch so a
                    // mission exit that lands back in preflight never sits
                    // in a terminal state that would immediately relaunch.
                    self.page = PreflightPage::Loadout;
                    self.loading_ticks = 0;
                    PreflightOutcome::Launch
                } else {
                    PreflightOutcome::None
                }
            }
        };
        if !self.loading_interstitial && self.page == PreflightPage::Loading {
            // The multiplayer loadout editor uses Launch as its completion
            // signal, not as a mission launch: leave the flow parked behind
            // the completed loadout exactly like the ordinary countdown tail,
            // but produce that completion on the same input quantum.
            self.page = PreflightPage::Loadout;
            self.loading_ticks = 0;
            return PreflightOutcome::Launch;
        }
        // The map redraw's auto-pan runs whenever the modal stays on the
        // map page and no control's press latch is armed.
        if self.page == PreflightPage::Map && self.press_flash.is_none() {
            self.map_pan_tick(jim);
        }
        outcome
    }

    /// One dispatch pass over a page's control table - the oracle walks
    /// records in order and the first enabled match wins. Press-edge
    /// hit-testing precedes the key-byte drain exactly like 004bd1b0.
    fn dispatch(
        &mut self,
        table: &[ControlRecord],
        loadout: &mut Option<&mut LoadoutState>,
        jim: Option<&JimFile>,
        input: &InputState,
        mouse: &MouseState,
    ) -> PreflightOutcome {
        // `ui_mouse_hit_test` 004b85e5 runs every modal tick on the page
        // table: the new-press mask DAT_004b86b1 is `held & !tracker`,
        // the tracker DAT_004b86b2 is rewritten to the held mask, and the
        // hovered record's +0x12 byte selects the cursor variant - all
        // independent of any button being down. The composite draws at
        // the end of each page redraw.
        let held = mouse.buttons & 7;
        // `press_edges` is the shell's already-consumed press mask - a
        // strict subset of `held` on real frames, merged here so synthetic
        // edge-only states dispatch identically.
        let edge = (held & !self.mouse_buttons_prev) | (mouse.press_edges & 7);
        self.mouse_buttons_prev = held;
        self.cursor_pos = mouse.position;
        self.cursor_variant = 0;
        if let Some((x, y)) = mouse.position {
            if let Some(record) = table.iter().find(|record| record.rect.contains(x, y)) {
                self.cursor_variant = record.cursor;
            }
        }
        if edge != 0 {
            if let Some((x, y)) = mouse.position {
                for (index, record) in table.iter().enumerate() {
                    if !record.rect.contains(x, y) {
                        continue;
                    }
                    // The first containing record wins the press - a
                    // disabled record still eats it. Its +0x11 byte ANDs
                    // into the button tracker: the edge strips' 0x00
                    // clears the tracker so the callback refires every
                    // tick while the button is held.
                    if record.repeat {
                        self.mouse_buttons_prev = 0;
                    }
                    if !Self::record_enabled(record, loadout.as_deref()) {
                        return PreflightOutcome::None;
                    }
                    // LAB_004bd1ff: the pan countdown DAT_004bc320 zeroes
                    // on every activation, the latch arms, then the
                    // callback runs.
                    self.map_pan_ticks = 0;
                    self.arm_press_flash(record, index);
                    return self.fire(record.action, loadout, jim, mouse);
                }
            }
        }
        for &event in &input.events {
            let Some(code) = oracle_scancode(event) else {
                continue;
            };
            for (index, record) in table.iter().enumerate() {
                if !Self::record_enabled(record, loadout.as_deref()) || record.key != code {
                    continue;
                }
                self.map_pan_ticks = 0;
                self.arm_press_flash(record, index);
                let page = self.page;
                let outcome = self.fire(record.action, loadout, jim, mouse);
                // A page switch retargets the oracle's table pointer; the
                // remaining queued keys drain against the new table next
                // quantum, not against this stale one.
                if outcome != PreflightOutcome::None || self.page != page {
                    return outcome;
                }
                break;
            }
        }
        PreflightOutcome::None
    }

    /// Record dword[7] sign-bit test plus the runtime state the oracle
    /// writes back: the increment cells disable when no active hardpoint
    /// remains (004bddf6's enabled high-bit), decrements when the family
    /// count is zero. Mouse-only records still hit-test enabled.
    fn record_enabled(record: &ControlRecord, loadout: Option<&LoadoutState>) -> bool {
        if !record.enabled {
            return false;
        }
        match record.action {
            PreflightAction::OrdnanceUp(_) => {
                loadout.is_some_and(|state| state.increment_enabled())
            }
            PreflightAction::OrdnanceDown(family) => {
                loadout.is_some_and(|state| state.decrement_enabled(family))
            }
            // Host deviation: airframes without EFAMS geometry never expose
            // the boundary toggle - the control goes inert like a disabled
            // oracle record instead of flipping a meaningless flag.
            PreflightAction::ToggleEfams => {
                loadout.is_some_and(|state| state.efams_capable())
            }
            _ => true,
        }
    }

    /// The byte-+0x11 latch: a negative aux byte arms the pressed variant
    /// for five modal ticks, and while armed the map redraw's auto-pan is
    /// suppressed (DAT_004bc2a0 != 0 skips the pan block).
    fn arm_press_flash(&mut self, record: &ControlRecord, index: usize) {
        if record.flash_arm {
            self.press_flash = Some(index as u8);
            self.press_flash_ticks = 5;
        }
    }

    fn decay_press_flash(&mut self) {
        if self.press_flash.is_some() {
            self.press_flash_ticks = self.press_flash_ticks.saturating_sub(1);
            if self.press_flash_ticks == 0 {
                self.press_flash = None;
            }
        }
    }

    /// 004bd8f1: DAT_004bc375 nonzero jumps straight to the launch path;
    /// only an initialized loadout shows the page.
    fn install_loadout_or_launch(&mut self, loadout: &mut Option<&mut LoadoutState>) {
        if loadout
            .as_deref()
            .is_some_and(|state| state.controls_initialized())
        {
            self.page = PreflightPage::Loadout;
        } else {
            self.page = PreflightPage::Loading;
            self.loading_ticks = 0;
        }
    }

    /// Run one record callback - the bodies live on the host side as
    /// page/state transitions rather than function pointers.
    fn fire(
        &mut self,
        action: PreflightAction,
        loadout: &mut Option<&mut LoadoutState>,
        jim: Option<&JimFile>,
        mouse: &MouseState,
    ) -> PreflightOutcome {
        match action {
            PreflightAction::ExitModal => return PreflightOutcome::ExitPreflight,
            PreflightAction::PageBack => {
                self.briefing_page = self.briefing_page.saturating_sub(1);
            }
            PreflightAction::PageForward => {
                // 004bda1b: advance only while the last redraw's overflow
                // byte DAT_004bc321 is set, and only while the page-top
                // stack DAT_004bc2bc stays under its 0x50-byte cap - the
                // depth byte counts pushed dwords, so 21 pushes fit.
                if self.briefing_overflow_flag.get() && self.briefing_page < 21 {
                    self.briefing_page += 1;
                }
            }
            PreflightAction::InstallMapPage => {
                // 004bda67: map table, selection reset to record 0, one
                // pan-countdown frame, redraw = the map loop.
                self.page = PreflightPage::Map;
                self.map_selected = 0;
                self.map_vel = (0, 0);
                self.map_pan_ticks = 1;
                if !self.map_pan_inited {
                    self.map_pan_inited = true;
                    if let Some(record) =
                        jim.and_then(|jim| jim_record_at_index(jim, self.map_selected))
                    {
                        self.map_pan = map_pan_offset(record);
                    }
                }
            }
            PreflightAction::InstallBriefingPage => {
                self.page = PreflightPage::Briefing;
            }
            PreflightAction::InstallLoadoutOrLaunch => self.install_loadout_or_launch(loadout),
            PreflightAction::InstallAircraftPage => {
                // Host insertion into the oracle chain: the aircraft page
                // appears only when selection is enabled and the registry
                // offers more than the always-present Comanche. Otherwise
                // the chain collapses back onto the oracle behavior.
                if self.aircraft_enabled && self.aircraft_rows.len() > 1 {
                    self.page = PreflightPage::Aircraft;
                } else {
                    self.install_loadout_or_launch(loadout);
                }
            }
            PreflightAction::BackFromLoadout => {
                if self.aircraft_enabled && self.aircraft_rows.len() > 1 {
                    self.page = PreflightPage::Aircraft;
                } else {
                    self.page = PreflightPage::Map;
                    self.map_selected = 0;
                    self.map_vel = (0, 0);
                    self.map_pan_ticks = 1;
                }
            }
            PreflightAction::AircraftSelectPrev => {
                let row_count = self.aircraft_rows.len();
                if row_count > 0 {
                    let next = if self.aircraft_index == 0 {
                        row_count - 1
                    } else {
                        self.aircraft_index - 1
                    };
                    self.set_aircraft_index(next);
                }
            }
            PreflightAction::AircraftSelectNext => {
                let row_count = self.aircraft_rows.len();
                if row_count > 0 {
                    let next = (self.aircraft_index + 1) % row_count;
                    self.set_aircraft_index(next);
                }
            }
            PreflightAction::AircraftPick(row) => {
                // Mouse hit records address visible window slots; the
                // registry row they select is offset by the scroll window.
                let row = self.aircraft_scroll + row as usize;
                if row < self.aircraft_rows.len() {
                    self.set_aircraft_index(row);
                }
            }
            PreflightAction::LaunchLoadout => {
                self.page = PreflightPage::Loading;
                self.loading_ticks = 0;
            }
            PreflightAction::SelectFirst => {
                self.map_selected = 0;
                self.aim_pan_on_selection_change(jim);
            }
            PreflightAction::SelectPrev => {
                // 004bdb7a: decrement then undo when it went negative.
                self.map_selected = self.map_selected.saturating_sub(1);
                self.aim_pan_on_selection_change(jim);
            }
            PreflightAction::SelectNext => {
                // 004bdb39: increment only while under the bound.
                let max = jim.map_or(0, jim_index_max);
                if self.map_selected < max {
                    self.map_selected += 1;
                }
                self.aim_pan_on_selection_change(jim);
            }
            PreflightAction::SelectLast => {
                self.map_selected = jim.map_or(0, jim_index_max);
                self.aim_pan_on_selection_change(jim);
            }
            PreflightAction::Zoom1x => self.set_map_zoom(0),
            PreflightAction::Zoom2x => self.set_map_zoom(1),
            PreflightAction::PanUp => self.pan_nudge(0, -1, jim),
            PreflightAction::PanLeft => self.pan_nudge(-1, 0, jim),
            PreflightAction::PanDown => self.pan_nudge(0, 1, jim),
            PreflightAction::PanRight => self.pan_nudge(1, 0, jim),
            PreflightAction::MapPick => self.map_pick(jim, mouse),
            PreflightAction::OrdnanceUp(family) => {
                if let Some(state) = loadout.as_deref_mut() {
                    state.increment(family);
                }
            }
            PreflightAction::OrdnanceDown(family) => {
                if let Some(state) = loadout.as_deref_mut() {
                    state.decrement(family);
                }
            }
            PreflightAction::ToggleEfams => {
                if let Some(state) = loadout.as_deref_mut() {
                    state.toggle_efams();
                }
            }
            PreflightAction::ResetLoadout => {
                if let Some(state) = loadout.as_deref_mut() {
                    state.reset_to_defaults();
                }
            }
        }
        PreflightOutcome::None
    }

    /// 004bdc79 shared zoom body: set the zoom byte, zero velocity, arm
    /// one countdown tick, then shift the pan by the quartered interior
    /// extents - added zooming in (the new zoom byte equals 1 skips the
    /// negation), subtracted zooming back out.
    fn set_map_zoom(&mut self, zoom: u8) {
        if zoom == self.map_zoom {
            return;
        }
        self.map_zoom = zoom;
        self.map_vel = (0, 0);
        self.map_pan_ticks = 1;
        if zoom == 1 {
            self.map_pan.0 += MAP_ZOOM_SHIFT_X;
            self.map_pan.1 += MAP_ZOOM_SHIFT_Y;
        } else {
            self.map_pan.0 -= MAP_ZOOM_SHIFT_X;
            self.map_pan.1 -= MAP_ZOOM_SHIFT_Y;
        }
    }

    /// Pan-extent bounds (DAT_004bc2ac..b8): min/max of all record
    /// coordinates minus the 200 px clip half-extent, per axis.
    fn pan_bounds(jim: Option<&JimFile>) -> (i32, i32, i32, i32) {
        let mut bounds = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        if let Some(jim) = jim {
            for (_, record) in jim_indexed_records(jim) {
                let (x, y) = (i32::from(record.x), i32::from(record.y));
                bounds.0 = bounds.0.min(x);
                bounds.1 = bounds.1.max(x);
                bounds.2 = bounds.2.min(y);
                bounds.3 = bounds.3.max(y);
            }
        }
        if bounds.0 > bounds.1 {
            return (0, 0, 0, 0);
        }
        (
            bounds.0 - MAP_PAN_BOUND_HALF,
            bounds.1 - MAP_PAN_BOUND_HALF,
            bounds.2 - MAP_PAN_BOUND_HALF,
            bounds.3 - MAP_PAN_BOUND_HALF,
        )
    }

    /// Edge-strip nudge: one countdown tick at `16 >> zoom` units in the
    /// strip's direction, suppressed when the resulting pan would cross
    /// the record-extent bound on that side.
    fn pan_nudge(&mut self, dir_x: i32, dir_y: i32, jim: Option<&JimFile>) {
        let step = MAP_PAN_STEP_BASE >> self.map_zoom;
        let (min_x, max_x, min_y, max_y) = Self::pan_bounds(jim);
        let mut vx = dir_x * step;
        let mut vy = dir_y * step;
        if vx < 0 && self.map_pan.0 + vx < min_x {
            vx = 0;
        }
        if vx > 0 && self.map_pan.0 + vx > max_x {
            vx = 0;
        }
        if vy < 0 && self.map_pan.1 + vy < min_y {
            vy = 0;
        }
        if vy > 0 && self.map_pan.1 + vy > max_y {
            vy = 0;
        }
        self.map_vel = (vx, vy);
        self.map_pan_ticks = 1;
    }

    /// Whole-map click 004bcffb: cursor → world coordinates through the
    /// clip origin and zoom, then the nearest live record wins the
    /// selection when its distance² stays under 0x300.
    fn map_pick(&mut self, jim: Option<&JimFile>, mouse: &MouseState) {
        let (Some(jim), Some((x, y))) = (jim, mouse.position) else {
            return;
        };
        let world_x = self.map_pan.0 + ((x - MAP_CLIP.0) >> self.map_zoom);
        let world_y = self.map_pan.1 + ((y - MAP_CLIP.1) >> self.map_zoom);
        let mut best = i64::MAX;
        let mut best_index = None;
        for (index, record) in jim_indexed_records(jim) {
            let dx = i64::from(record.x) - world_x as i64;
            let dy = i64::from(record.y) - world_y as i64;
            let dist2 = dx * dx + dy * dy;
            if dist2 < best {
                best = dist2;
                best_index = Some(index);
            }
        }
        if best <= MAP_PICK_LIMIT {
            if let Some(index) = best_index {
                self.map_selected = index;
                self.aim_pan_on_selection_change(Some(jim));
            }
        } else {
            // Missed every marker: velocity clears and the countdown
            // resumes the recenter on the standing selection.
            self.map_vel = (0, 0);
            self.map_pan_ticks = 1;
        }
    }

    /// Free-pan selection follower: oracle mode lets the next idle redraw
    /// re-aim on its own (every activation zeroes DAT_004bc320 first), but
    /// `free_pan` suppresses that re-aim, so selection changes must arm
    /// the recenter explicitly to keep the map tracking the marker.
    fn aim_pan_on_selection_change(&mut self, jim: Option<&JimFile>) {
        if self.free_pan {
            self.aim_pan_at_selection(jim);
        }
    }

    /// Re-aim the pan velocity at centering the selected record -
    /// `(rec − view_half >> zoom − pan) / (30 >> zoom)` - and arm the
    /// countdown. The oracle's idle recenter calls this every time
    /// DAT_004bc320 runs out; free-pan mode calls it only when the
    /// selection moves. Returns false for a zero-class record (sentinel
    /// or empty file), where the oracle clears the countdown and skips
    /// the pan block entirely.
    fn aim_pan_at_selection(&mut self, jim: Option<&JimFile>) -> bool {
        let Some(record) = jim.and_then(|jim| jim_record_at_index(jim, self.map_selected)) else {
            return false;
        };
        let divisor = MAP_RECENTER_DIVISOR >> self.map_zoom;
        let half_x = MAP_VIEW_HALF_W >> self.map_zoom;
        let half_y = MAP_VIEW_HALF_H >> self.map_zoom;
        self.map_vel.0 = (i32::from(record.x) - half_x - self.map_pan.0) / divisor;
        self.map_vel.1 = (i32::from(record.y) - half_y - self.map_pan.1) / divisor;
        self.map_pan_ticks = divisor as u8;
        true
    }

    /// The map redraw's auto-pan (LAB_004bcb8a): when the countdown runs
    /// out and no control's press latch is armed, the velocity re-aims at
    /// centering the selected record - then each tick applies it once.
    /// Under `free_pan` the idle re-aim is skipped so manual pans hold
    /// their position; the velocity is zeroed so nothing keeps drifting.
    fn map_pan_tick(&mut self, jim: Option<&JimFile>) {
        if self.map_pan_ticks == 0 {
            if self.free_pan {
                self.map_vel = (0, 0);
                return;
            }
            if !self.aim_pan_at_selection(jim) {
                return;
            }
        }
        self.map_pan_ticks -= 1;
        self.map_pan.0 += self.map_vel.0;
        self.map_pan.1 += self.map_vel.1;
    }
}

// ---------------------------------------------------------------------------
// Rendering - native 640×480 indexed framebuffer.
//
// The preflight screens run at the oracle's menus video mode: CC_SCRN5 /
// BUTTNS / COM3_LDN decode at 640×480, the control table's hit rectangles
// are design coordinates used unscaled, and the briefing body goes through
// a byte-decoded reconstruction of the FONTMGR text-box renderer
// (redraw `FUN_004bd974` → outer loop `FUN_00413312` → per-line measure
// `00412e5b` + state scan).
// ---------------------------------------------------------------------------

/// Briefing text window in oracle design coordinates. The box-activate path
/// installs (119,52)-(519,452); the renderer decrements the far edges to the
/// 518/451 inner limits and derives the 319 center and 399 px inner width.
const TEXT_LEFT: i32 = 119;
const TEXT_TOP: i32 = 52;
const TEXT_RIGHT: i32 = 518;
const TEXT_BOTTOM: i32 = 451;
const TEXT_CENTER: i32 = (TEXT_LEFT + TEXT_RIGHT + 1) / 2;
const TEXT_INNER: i32 = TEXT_RIGHT - TEXT_LEFT;
/// Oracle font-resolution class added to `|0`..`|9` digits at the menus
/// 640×480 mode: bank 0 resolves to table index 6 (HUD16).
const PREFLIGHT_FONT_CLASS: usize = 6;
/// Screen-interior clear rect - the second box the panel-activate path
/// computes - and its dark-green palette index.
const INTERIOR: (i32, i32, i32, i32) = (80, 49, 476, 403);
const INTERIOR_INDEX: u8 = 18;

/// One control-table button record: hit rect, BUTTNS strip slot (38 px
/// tiles), and an optional FONTMGR label (text, font table index).
struct ControlButton {
    rect: (i32, i32, i32, i32),
    slot: usize,
    label: Option<(&'static str, usize)>,
}

/// The 0x4b9db8 control table in record order: BACK, NEXT, scroll-up,
/// scroll-down, page-back, page-forward, 1X, 2X. BUTTNS slot index is the
/// record's aux offset divided by the 38 px tile pitch.
const CONTROLS: [ControlButton; 8] = [
    ControlButton {
        rect: (585, 310, 623, 350),
        slot: 8,
        label: Some(("BACK", 6)),
    },
    ControlButton {
        rect: (585, 388, 623, 428),
        slot: 9,
        label: Some(("NEXT", 6)),
    },
    ControlButton {
        rect: (17, 310, 55, 350),
        slot: 6,
        label: None,
    },
    ControlButton {
        rect: (17, 388, 55, 428),
        slot: 7,
        label: None,
    },
    ControlButton {
        rect: (17, 153, 55, 193),
        slot: 4,
        label: None,
    },
    ControlButton {
        rect: (17, 231, 55, 271),
        slot: 5,
        label: None,
    },
    ControlButton {
        rect: (585, 153, 621, 193),
        slot: 0,
        label: Some(("1X", 7)),
    },
    ControlButton {
        rect: (585, 231, 621, 271),
        slot: 1,
        label: Some(("2X", 7)),
    },
];

/// BUTTNS variant rows: 0 = white/enabled, 1 = dim/disabled, 2 = green.
const ROW_WHITE: usize = 0;
const ROW_DIM: usize = 1;
const ROW_GREEN: usize = 2;

/// Pen index for one glyph bitmap intensity under the oracle's compact
/// sub-4bpp pen table - identical to `draw_menu_glyph_text`'s mapping.
fn glyph_pen(font: &FntFont, ramp: &[u8; 24], intensity: u8) -> u8 {
    if font.bits_per_pixel() >= 4 {
        ramp[(intensity as usize).min(15)]
    } else {
        match intensity {
            1 => ramp[1],
            2 => ramp[9],
            _ => 0,
        }
    }
}

fn font_metrics(fonts: &MenuFonts, index: usize) -> (i32, i32, i32) {
    fonts
        .bank_index(index & 15)
        .map(|font| {
            (
                i32::from(font.cell_height),
                i32::from(font.baseline_offset),
                i32::from(font.horizontal_spacing),
            )
        })
        .unwrap_or((13, 6, 2))
}

fn font_advance(fonts: &MenuFonts, index: usize, byte: u8) -> i32 {
    fonts
        .bank_index(index & 15)
        .map(|font| font.advance_width(byte))
        .unwrap_or(8)
}

/// Consume the variable/conditional escape tail after `|X`: the oracle
/// dispatcher's operand digit conversion (ASCII > '9' folds into the hex
/// sequence) followed by an optional one-byte suffix.
fn operand_nibble(byte: u8) -> i32 {
    let adjusted = if byte > b'9' {
        byte.wrapping_sub(7)
    } else {
        byte
    };
    adjusted.wrapping_sub(b'0') as i8 as i32 & 15
}

fn conditional_escape_len(tail: &[u8]) -> usize {
    // [name(1-2)] [op] [operand] [suffix?] - mirrors the oracle conditional
    // evaluator's consumption; the suffix is one of a lowercase color, '<',
    // '!', or a marker glyph byte.
    let mut escape_len = 1usize; // variable first letter already assumed consumed
    if tail.first() == Some(&b'A')
        && tail
            .get(1)
            .is_some_and(|byte| matches!(byte, b'=' | b'!' | b'<' | b'>' | b'.' | b':' | b'+'))
    {
        escape_len = 2;
    }
    escape_len += 1; // operator
    escape_len += 1; // operand digit
    if tail.get(escape_len - 1).is_some() {
        escape_len += 1; // suffix byte
    }
    escape_len
}

/// FONTMGR text-box renderer byte-decoded from the oracle preflight redraw
/// chain. The renderer re-walks the raw escape-carrying text from its start
/// on every page: `accum` is the oracle's `0x412554` vertical accumulator -
/// each line adds its max baseline before drawing and its descent
/// (cell − baseline + 1) after. A line wraps at the last space once
/// accumulated glyph advances reach the 399 px inner width; `|-` draws a
/// one-pixel rule two rows below the separator line's accumulated top and
/// advances only 7; `|/` aborts the page once its line sits within five
/// cell heights of the box bottom, which is the overflow flag driving the
/// NEXT button's page-top arithmetic (`next = top − stop + TEXT_TOP`).
///
/// Returns `(stop_accum, overflowed)`. With `emit` false the state machine
/// runs without framebuffer writes, which is how page tops are derived.
fn render_box_text(
    out: &mut [u8],
    width: usize,
    height: usize,
    fonts: &MenuFonts,
    ramps: &[[u8; 24]; 9],
    text: &str,
    start_top: i32,
    emit: bool,
) -> (i32, bool) {
    let bytes = text.as_bytes();
    let byte_len = bytes.len();
    let mut cursor = 0usize;
    let mut accum = start_top;
    let mut font_index = PREFLIGHT_FONT_CLASS;
    let mut color = fontmgr::TextColor::White;
    let mut mode = fontmgr::justification::LEFT;
    let mut pen_keep = TEXT_CENTER;
    let mut join = false;
    let mut terminated = false;

    while cursor < byte_len && !terminated {
        // ---- measure pass: one display segment ----
        let seg_start = cursor;
        let mut seg_width = 0i32;
        let mut cell = 0i32;
        let mut base = 0i32;
        let mut first_glyph = true;
        let mut breakpoint: Option<(usize, i32, i32, i32, usize)> = None;
        let mut seg_end = byte_len;
        let mut byte_index = cursor;
        while byte_index < byte_len {
            let byte = bytes[byte_index];
            if byte == b'|' && byte_index + 1 < byte_len {
                let escape = bytes[byte_index + 1];
                match escape {
                    b'|' => {
                        seg_end = (byte_index + 2).min(byte_len);
                        break;
                    }
                    b'/' => {
                        seg_end = (byte_index + 2).min(byte_len);
                        break;
                    }
                    b'0'..=b'9' => {
                        font_index = (escape - b'0') as usize + PREFLIGHT_FONT_CLASS;
                        let (fc, fb, _) = font_metrics(fonts, font_index);
                        cell = cell.max(fc);
                        base = base.max(fb);
                        byte_index += 2;
                    }
                    b'w' | b'l' | b'x' | b'd' | b'r' | b'g' | b'b' | b'y' | b'o' => {
                        if let Some(next) = fontmgr::TextColor::from_escape(escape as char) {
                            color = next;
                        }
                        byte_index += 2;
                    }
                    b'-' => {
                        cell = 6;
                        base = 0;
                        first_glyph = false;
                        byte_index += 2;
                    }
                    b'.' => {
                        mode = fontmgr::justification::CENTER;
                        byte_index += 2;
                    }
                    b'<' => {
                        mode = fontmgr::justification::LEFT;
                        byte_index += 2;
                    }
                    b'>' => {
                        mode = fontmgr::justification::RIGHT;
                        byte_index += 2;
                    }
                    b'=' => {
                        join = true;
                        byte_index += 2;
                    }
                    b'&' => {
                        pen_keep = TEXT_CENTER;
                        mode = 3;
                        byte_index += 2;
                    }
                    b';' => {
                        let digit = bytes.get(byte_index + 2).copied().unwrap_or(b'0');
                        pen_keep = TEXT_LEFT + operand_nibble(digit) * (TEXT_INNER >> 4);
                        mode = 3;
                        byte_index += 3;
                    }
                    b',' => {
                        let step = TEXT_INNER >> 3;
                        pen_keep = TEXT_LEFT + ((pen_keep - TEXT_LEFT) / step + 1) * step;
                        mode = 3;
                        byte_index += 2;
                    }
                    b'~' => {
                        byte_index += 2;
                        for _ in 0..8 {
                            if byte_index < byte_len {
                                byte_index += 1;
                            }
                        }
                    }
                    b'{' => {
                        byte_index += 2;
                        while byte_index < byte_len && bytes[byte_index] != b'}' {
                            byte_index += 1;
                        }
                        if byte_index < byte_len {
                            byte_index += 1;
                        }
                    }
                    b'c' => byte_index += 4,
                    b'$' => byte_index += 3,
                    b'#' => {
                        byte_index += if bytes.get(byte_index + 2) == Some(&b'#') {
                            3
                        } else {
                            4
                        };
                    }
                    other if other.is_ascii_uppercase() || (b'@'..=b'^').contains(&other) => {
                        byte_index += 2 + conditional_escape_len(&bytes[byte_index + 2..]);
                    }
                    _ => byte_index += 2,
                }
                continue;
            }
            if seg_width >= TEXT_INNER {
                // Wrap at the last recorded space; metrics and the font
                // pointer rewind to the breakpoint exactly as the oracle's
                // saved 0x41258x block does.
                match breakpoint {
                    Some((break_pos, break_width, break_cell, break_base, break_font)) => {
                        seg_end = break_pos;
                        seg_width = break_width;
                        cell = break_cell;
                        base = break_base;
                        font_index = break_font;
                    }
                    None => seg_end = byte_index,
                }
                break;
            }
            match byte {
                b'<' => {
                    seg_end = byte_index;
                    terminated = true;
                    break;
                }
                b'\r' | b'\n' => {
                    if join {
                        breakpoint = Some((
                            byte_index + 1,
                            seg_width,
                            cell,
                            base,
                            font_index,
                        ));
                        seg_width += font_advance(fonts, font_index, b' ');
                        if first_glyph {
                            let (fc, fb, _) = font_metrics(fonts, font_index);
                            cell = cell.max(fc);
                            base = base.max(fb);
                            first_glyph = false;
                        }
                        byte_index += 1;
                    } else if byte == b'\r'
                        && byte_index >= 1
                        && bytes[byte_index - 1] == b'|'
                    {
                        byte_index += 1;
                    } else {
                        seg_end = byte_index
                            + if byte == b'\r' && bytes.get(byte_index + 1) == Some(&b'\n') {
                                2
                            } else {
                                1
                            };
                        break;
                    }
                }
                _ => {
                    if byte == b' ' {
                        breakpoint = Some((
                            byte_index + 1,
                            seg_width,
                            cell,
                            base,
                            font_index,
                        ));
                    }
                    seg_width += font_advance(fonts, font_index, byte);
                    if first_glyph {
                        let (fc, fb, _) = font_metrics(fonts, font_index);
                        cell = cell.max(fc);
                        base = base.max(fb);
                        first_glyph = false;
                    }
                    byte_index += 1;
                }
            }
        }
        if byte_index >= byte_len {
            seg_end = byte_len;
            terminated = true;
        }
        // Line epilogue: no glyph ever folded font metrics - apply the
        // persistent font's so blank lines keep their advance.
        if first_glyph {
            let (fc, fb, _) = font_metrics(fonts, font_index);
            cell = cell.max(fc);
            base = base.max(fb);
        }
        // The measurement epilogue removes one trailing horizontal-spacing
        // unit of the last active font.
        if seg_width > 0 {
            seg_width = (seg_width - font_metrics(fonts, font_index).2).max(0);
        }
        // Bottom guard: a line whose cell would cross the box bottom aborts
        // the page before any of it draws.
        if accum + cell > TEXT_BOTTOM {
            return (accum, true);
        }

        let pen_x = match mode {
            fontmgr::justification::RIGHT => TEXT_RIGHT - seg_width,
            fontmgr::justification::CENTER => TEXT_CENTER - seg_width / 2,
            3 => pen_keep,
            _ => TEXT_LEFT,
        };
        accum += base;

        // ---- state scan: draw the measured segment ----
        let mut pen = pen_x;
        let mut byte_index = seg_start;
        while byte_index < seg_end {
            let byte = bytes[byte_index];
            if byte == b'|' && byte_index + 1 < byte_len {
                let escape = bytes[byte_index + 1];
                match escape {
                    b'|' => break,
                    b'/' => {
                        if accum + 5 * cell >= TEXT_BOTTOM {
                            return (accum, true);
                        }
                        byte_index += 2;
                        continue;
                    }
                    b'0'..=b'9' => {
                        font_index = (escape - b'0') as usize + PREFLIGHT_FONT_CLASS;
                        byte_index += 2;
                        continue;
                    }
                    b'w' | b'l' | b'x' | b'd' | b'r' | b'g' | b'b' | b'y' | b'o' => {
                        if let Some(next) = fontmgr::TextColor::from_escape(escape as char) {
                            color = next;
                        }
                        byte_index += 2;
                        continue;
                    }
                    b'-' => {
                        if emit {
                            let pen_index = ramps[text_color_slot(color)][1];
                            let row = accum + 2;
                            if row >= 0 && row < height as i32 {
                                for x in TEXT_LEFT..TEXT_RIGHT - 1 {
                                    if x >= 0 && x < width as i32 {
                                        out[row as usize * width + x as usize] = pen_index;
                                    }
                                }
                            }
                        }
                        byte_index += 2;
                        continue;
                    }
                    b'.' => mode = fontmgr::justification::CENTER,
                    b'<' => mode = fontmgr::justification::LEFT,
                    b'>' => mode = fontmgr::justification::RIGHT,
                    b'=' => join = true,
                    b'&' => {
                        pen = TEXT_CENTER;
                        mode = 3;
                    }
                    b';' => {
                        let digit = bytes.get(byte_index + 2).copied().unwrap_or(b'0');
                        pen = TEXT_LEFT + operand_nibble(digit) * (TEXT_INNER >> 4);
                        mode = 3;
                        byte_index += 3;
                        continue;
                    }
                    b',' => {
                        let step = TEXT_INNER >> 3;
                        pen = TEXT_LEFT + ((pen - TEXT_LEFT) / step + 1) * step;
                        mode = 3;
                    }
                    b'~' => {
                        byte_index += 2;
                        for _ in 0..8 {
                            if byte_index < byte_len {
                                byte_index += 1;
                            }
                        }
                        continue;
                    }
                    b'{' => {
                        byte_index += 2;
                        while byte_index < byte_len && bytes[byte_index] != b'}' {
                            byte_index += 1;
                        }
                        if byte_index < byte_len {
                            byte_index += 1;
                        }
                        continue;
                    }
                    b'c' => {
                        byte_index += 4;
                        continue;
                    }
                    b'$' => {
                        byte_index += 3;
                        continue;
                    }
                    b'#' => {
                        byte_index += if bytes.get(byte_index + 2) == Some(&b'#') {
                            3
                        } else {
                            4
                        };
                        continue;
                    }
                    other if other.is_ascii_uppercase() || (b'@'..=b'^').contains(&other) => {
                        byte_index += 2 + conditional_escape_len(&bytes[byte_index + 2..]);
                        continue;
                    }
                    _ => {
                        byte_index += 2;
                        continue;
                    }
                }
                byte_index += 2;
                continue;
            }
            match byte {
                b'<' => {
                    terminated = true;
                    break;
                }
                b'\r' => {
                    if join {
                        pen += font_advance(fonts, font_index, b' ');
                    }
                    byte_index += 1;
                }
                b'\n' => byte_index += 1,
                _ => {
                    if emit {
                        if let Some(font) = fonts.bank_index(font_index & 15) {
                            let cell_top = accum - i32::from(font.baseline_offset);
                            let glyph_width =
                                i32::from(font.glyph(byte).map(|glyph| glyph.width).unwrap_or(0));
                            let outside = pen > TEXT_RIGHT
                                || pen + glyph_width - 1 < TEXT_LEFT
                                || cell_top > TEXT_BOTTOM
                                || cell_top + i32::from(font.cell_height) <= TEXT_TOP;
                            if !outside {
                                if let Some(glyph) = font.glyph(byte) {
                                    let glyph_top = cell_top + i32::from(glyph.y_offset);
                                    let ramp = &ramps[text_color_slot(color)];
                                    for row in 0..glyph.rows as usize {
                                        let y = glyph_top + row as i32;
                                        if y < 0 || y >= height as i32 {
                                            continue;
                                        }
                                        for column in 0..glyph.width as usize {
                                            let intensity = glyph.pixel(column, row);
                                            if intensity == 0 {
                                                continue;
                                            }
                                            let x = pen + column as i32;
                                            if x < TEXT_LEFT || x > TEXT_RIGHT {
                                                continue;
                                            }
                                            out[y as usize * width + x as usize] =
                                                glyph_pen(font, ramp, intensity);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    pen += font_advance(fonts, font_index, byte);
                    byte_index += 1;
                }
            }
        }
        accum += cell - base + 1;
        cursor = seg_end;
    }
    (accum, false)
}

/// Oracle page-top for briefing page `page`: the render starts at TEXT_TOP;
/// each NEXT pushes `next = top − stop + TEXT_TOP` when the render aborted
/// on a `|/` break or the bottom guard. Derived by measure-only passes.
pub(crate) fn briefing_page_top(fonts: &MenuFonts, text: &str, page: usize) -> i32 {
    let mut top = TEXT_TOP;
    let mut scratch = Vec::new();
    for _ in 0..page {
        let (stop, overflowed) =
            render_box_text(&mut scratch, 0, 0, fonts, &[[0; 24]; 9], text, top, false);
        if !overflowed {
            break;
        }
        top = top - stop + TEXT_TOP;
    }
    top
}

/// Overflow flag for the current briefing page - DAT_004bc321, which the
/// NEXT/scroll-down enabled states and the PageForward gate follow.
pub(crate) fn briefing_overflow(fonts: &MenuFonts, text: &str, top: i32) -> bool {
    let mut scratch = Vec::new();
    render_box_text(&mut scratch, 0, 0, fonts, &[[0; 24]; 9], text, top, false).1
}

fn composite_screen_art(out: &mut [u8], art: Option<&MapArt>) {
    if let Some(art) = art {
        if art.width == 640 && art.height == 480 && art.pixels.len() == out.len() {
            out.copy_from_slice(&art.pixels);
            return;
        }
    }
    out.fill(0);
}

/// Blit the 38×40 BUTTNS tile for one control and draw its FONTMGR label.
/// The oracle blit right-aligns the tile inside the hit rect
/// (`dst_x = x1 − 38`); labels center inside the 38 px slot and sit on the
/// slot's vertical center through the font cell metrics.
fn draw_control(
    out: &mut [u8],
    width: usize,
    height: usize,
    fonts: &MenuFonts,
    ramps: &[[u8; 24]; 9],
    buttons: Option<&MapArt>,
    index: usize,
    row: usize,
) {
    let control = &CONTROLS[index];
    let (_, y0, x1, _) = control.rect;
    let dst_x = x1 - 38;
    let dst_y = y0;
    if let Some(art) = buttons {
        if art.width == 640 {
            for row_offset in 0..40i32 {
                let dest_y = dst_y + row_offset;
                if dest_y < 0 || dest_y >= height as i32 {
                    continue;
                }
                for col_offset in 0..38i32 {
                    let dest_x = dst_x + col_offset;
                    if dest_x < 0 || dest_x >= width as i32 {
                        continue;
                    }
                    let source_x = control.slot * 38 + col_offset as usize;
                    let source_y = row * 40 + row_offset as usize;
                    if source_y < art.height {
                        out[dest_y as usize * width + dest_x as usize] =
                            art.pixels[source_y * art.width + source_x];
                    }
                }
            }
        }
    }
    if let Some((label, font_index)) = control.label {
        let Some(font) = fonts.bank_index(font_index) else {
            return;
        };
        let text_width = (byte_chars(label)
            .map(|byte| font.advance_width(byte))
            .sum::<i32>()
            - i32::from(font.horizontal_spacing))
        .max(0);
        let pen_x = dst_x + (38 - text_width) / 2;
        let cell_top = dst_y + (40 - i32::from(font.cell_height)) / 2;
        let color = match row {
            ROW_DIM => fontmgr::TextColor::Dim,
            ROW_GREEN => fontmgr::TextColor::Green,
            _ => fontmgr::TextColor::White,
        };
        draw_menu_glyph_text(
            out,
            width,
            height,
            font,
            pen_x,
            cell_top,
            label,
            &ramps[text_color_slot(color)],
        );
    }
}

/// The oracle software cursor (`ui_cursor_composite` 004b86c0): a 16×16
/// AND/OR two-plane sprite stored at DAT_004b88a0. Initialization at
/// 004bcaa4 rewrites each color-plane cell as `(~AND) & DAT_004181b4`, so
/// opaque cells use the resolved bright-white pen and transparent cells keep
/// color zero; the 0xaa bytes in the static image are only placeholders. The
/// variant index comes from the hovered record's +0x12 byte via
/// `ui_mouse_hit_test`: 0 = crosshair, 1–4 = direction arrows. Bitmaps are the
/// effective post-initialization opaque cells; bit 15 of each row word is
/// column 0.
const CURSOR_PEN: [[u16; 16]; 5] = [
    // 0 - crosshair
    [
        0b0000000010000000, 0b0000000010000000, 0b0000000010000000, 0b0000000010000000,
        0b0000000010000000, 0b0000011111110000, 0b0000010010010000, 0b0000010000010000,
        0b1111111010111111, 0b0000010000010000, 0b0000010010010000, 0b0000011111110000,
        0b0000000010000000, 0b0000000010000000, 0b0000000010000000, 0b0000000010000000,
    ],
    // 1 - up arrow (top strip)
    [
        0b0000000011000000, 0b0000000111100000, 0b0000000111100000, 0b0000001111110000,
        0b0000001111110000, 0b0000011111111000, 0b0000011111111000, 0b0000111111111100,
        0b0000111111111100, 0b0000000011000000, 0b0000000011000000, 0b0000000011000000,
        0b0000000011000000, 0b0000000011000000, 0b0000000011000000, 0b0000000011000000,
    ],
    // 2 - down arrow (bottom strip)
    [
        0b0000000011000000, 0b0000000011000000, 0b0000000011000000, 0b0000000011000000,
        0b0000000011000000, 0b0000000011000000, 0b0000000011000000, 0b0000111111111100,
        0b0000111111111100, 0b0000011111111000, 0b0000011111111000, 0b0000001111110000,
        0b0000001111110000, 0b0000000111100000, 0b0000000111100000, 0b0000000011000000,
    ],
    // 3 - left arrow (left strip)
    [
        0, 0, 0, 0,
        0b0000000110000000, 0b0000011110000000, 0b0001111110000000, 0b0111111110000000,
        0b1111111111111111, 0b1111111111111111, 0b0111111110000000, 0b0001111110000000,
        0b0000011110000000, 0b0000000110000000, 0, 0,
    ],
    // 4 - right arrow (right strip)
    [
        0, 0, 0, 0,
        0b0000000110000000, 0b0000000111100000, 0b0000000111111000, 0b0000000111111110,
        0b1111111111111111, 0b1111111111111111, 0b0000000111111110, 0b0000000111111000,
        0b0000000111100000, 0b0000000110000000, 0, 0,
    ],
];
/// Hotspot table DAT_004b86b5 - five (x,y) pairs stored as five x bytes
/// then five y bytes: crosshair sits near-center, arrows point-tip.
const CURSOR_HOTSPOT: [(i32, i32); 5] = [(6, 8), (8, 0), (8, 15), (0, 8), (15, 8)];

/// Sprite composite: `dst = (mask & dst) | color` folded to per-pixel pen
/// writes at the sprite's opaque cells. Anchored at `pos − hotspot`, clipped
/// to the framebuffer.
fn draw_cursor(out: &mut [u8], width: usize, height: usize, x: i32, y: i32, variant: u8, pen: u8) {
    let variant = (variant as usize).min(CURSOR_PEN.len() - 1);
    let (hotspot_x, hotspot_y) = CURSOR_HOTSPOT[variant];
    for row in 0..16i32 {
        let dest_y = y - hotspot_y + row;
        if dest_y < 0 || dest_y >= height as i32 {
            continue;
        }
        for col in 0..16i32 {
            let dest_x = x - hotspot_x + col;
            if dest_x < 0 || dest_x >= width as i32 {
                continue;
            }
            let bit = 1u16 << (15 - col);
            if CURSOR_PEN[variant][row as usize] & bit != 0 {
                out[dest_y as usize * width + dest_x as usize] = pen;
            }
        }
    }
}

/// Blit all eight side buttons for one page. `rows` selects each control's
/// BUTTNS variant row (white/dim/green); `flash` marks the record index
/// whose 5-tick press latch is armed - drawn on the green variant like
/// the oracle's latched highlight.
fn draw_controls(
    out: &mut [u8],
    width: usize,
    height: usize,
    fonts: &MenuFonts,
    ramps: &[[u8; 24]; 9],
    buttons: Option<&MapArt>,
    rows: &[usize; 8],
    flash: Option<u8>,
) {
    for index in 0..CONTROLS.len() {
        let row = if flash == Some(index as u8) {
            ROW_GREEN
        } else {
            rows[index]
        };
        draw_control(out, width, height, fonts, ramps, buttons, index, row);
    }
}

impl PreflightFlow {
    pub fn render(
        &self,
        loadout: Option<&LoadoutState>,
        ord: Option<&OrdFile>,
        jim: Option<&JimFile>,
        mission_token: &str,
        out: &mut [u8],
        chrome: &MenuChrome,
        fonts: &MenuFonts,
        ramps: &[[u8; 24]; 9],
    ) {
        match self.page {
            PreflightPage::Briefing => self.render_briefing(out, fonts, ramps),
            PreflightPage::Map => self.render_map(
                ord,
                jim,
                mission_token,
                out,
                fonts,
                ramps,
                chrome.colors.indices[frontend_visuals::scheme_entry::WHITE_BRIGHT],
            ),
            PreflightPage::Aircraft => self.render_aircraft(out, fonts, ramps),
            PreflightPage::Loadout => {
                self.render_loadout(loadout, mission_token, out, fonts, ramps)
            }
            PreflightPage::Loading => self.render_loading(mission_token, out, fonts, ramps, chrome),
        }
        // Software cursor composite (ui_cursor_composite 004b86c0) - the
        // last step of every oracle page redraw; `cursor_pos`/`variant`
        // refresh each tick inside dispatch's hit-test pass.
        if let Some((x, y)) = self.cursor_pos {
            draw_cursor(out, 640, 480, x, y, self.cursor_variant, chrome.cursor_pen);
        }
    }

    fn render_briefing(&self, out: &mut [u8], fonts: &MenuFonts, ramps: &[[u8; 24]; 9]) {
        composite_screen_art(out, self.screen_art.as_ref());
        let top = briefing_page_top(fonts, &self.briefing_text, self.briefing_page);
        let overflow = briefing_overflow(fonts, &self.briefing_text, top);
        // The PageForward callback reads this byte on the next dispatch -
        // the oracle leaves it in DAT_004bc321 for exactly that purpose.
        self.briefing_overflow_flag.set(overflow);
        // Interior clear + side controls ahead of the text, in the oracle's
        // redraw order (fill → box text → button blit → palette flush).
        let (ix, iy, iw, ih) = INTERIOR;
        fill_rect(out, 640, 480, ix, iy, iw, ih, INTERIOR_INDEX);
        // Briefing control rows byte-matched to the oracle capture: BACK
        // green, NEXT white, ▲/« disabled at the top page, ▼ white while
        // text overflows below, »/1X/2X dim on the briefing page.
        let can_back = self.briefing_page > 0;
        let rows = [
            ROW_GREEN,
            ROW_WHITE,
            if can_back { ROW_WHITE } else { ROW_DIM },
            if overflow { ROW_WHITE } else { ROW_DIM },
            if can_back { ROW_WHITE } else { ROW_DIM },
            ROW_DIM,
            ROW_DIM,
            ROW_DIM,
        ];
        draw_controls(
            out,
            640,
            480,
            fonts,
            ramps,
            self.buttons_art.as_ref(),
            &rows,
            self.press_flash,
        );
        let mut text = self.briefing_text.clone();
        if text.is_empty() {
            text = "|wBRIEFING UNAVAILABLE".to_string();
        }
        render_box_text(out, 640, 480, fonts, ramps, &text, top, true);
    }

    fn render_map(
        &self,
        ord: Option<&OrdFile>,
        jim: Option<&JimFile>,
        mission_token: &str,
        out: &mut [u8],
        fonts: &MenuFonts,
        ramps: &[[u8; 24]; 9],
        route_pen: u8,
    ) {
        let _ = mission_token;
        composite_screen_art(out, self.screen_art.as_ref());
        // Oracle redraw `004bd974` + selected-record pass `004bd2a8`: fill
        // each key-colored interior run, repaint the runs from the 512²
        // filtered pan plane with modulo wrapping, then the FONTMGR
        // overlay - route polyline, class-glyph markers, and the selected
        // waypoint's dual-pass caption - then the control icons.
        if let (Some(art), Some(screen)) = (self.map_art.as_ref(), self.screen_art.as_ref()) {
            if let Some(plane) = art.plane.as_ref() {
                // The install action seeds `map_pan` through `map_pan_inited`;
                // a render that bypassed install (headless capture driving
                // the page field directly) falls back to the same recenter
                // target so the first painted frame matches.
                let (pan_x, pan_y) = if self.map_pan_inited {
                    self.map_pan
                } else {
                    jim.and_then(|jim| jim.waypoint_records.first())
                        .map(map_pan_offset)
                        .unwrap_or(self.map_pan)
                };
                let zoom = self.map_zoom;
                blit_map_viewport(out, screen, plane, pan_x, pan_y, zoom);
                if let Some(jim) = jim {
                    draw_map_route(out, jim, pan_x, pan_y, zoom, route_pen);
                    if let Some(font) = fonts.bank_index(MARKER_FONT_BANK) {
                        // Oracle order: every record's glyph in the `|d`
                        // dim ramp first, then the selected-record pass
                        // `004bd2a8` redraws only the selected glyph in
                        // the `|r` red ramp - the highlight follows the
                        // selection, not the record's class. Both pens are
                        // the runtime palette-resolved FONTMGR records, so
                        // the shading survives per-mission palette
                        // negotiation exactly like menu text.
                        let dim = &ramps[crate::menu_app::text_color_slot(fontmgr::TextColor::Dim)];
                        let red = &ramps[crate::menu_app::text_color_slot(fontmgr::TextColor::Red)];
                        for (_, record) in jim_indexed_records(jim) {
                            draw_map_marker(out, font, record, pan_x, pan_y, zoom, dim);
                        }
                        if let Some(record) = jim_record_at_index(jim, self.map_selected) {
                            draw_map_marker(out, font, record, pan_x, pan_y, zoom, red);
                        }
                    }
                    if let (Some(ord), Some(font)) = (ord, fonts.bank_index(CAPTION_FONT_BANK)) {
                        // Selected-record caption 004bd2a8: waypoint
                        // captions for the first group, `.ORD` objective
                        // names past the sentinel.
                        let waypoints = jim.waypoint_records.len();
                        let caption = if self.map_selected < waypoints {
                            jim.waypoint_caption(ord, self.map_selected)
                        } else if self.map_selected > waypoints {
                            jim.objective_caption(ord, self.map_selected - waypoints - 1)
                        } else {
                            None
                        };
                        if let Some(caption) = caption {
                            draw_map_caption(out, font, caption, route_pen);
                        }
                    }
                }
            }
        }
        // Map-screen control rows byte-matched to the oracle capture:
        // BACK/NEXT white/green, « dim, » white, ▲ dim, ▼ white, 1X dim,
        // 2X white.
        let rows = [
            ROW_WHITE, ROW_GREEN, ROW_DIM, ROW_WHITE, ROW_DIM, ROW_WHITE, ROW_DIM, ROW_WHITE,
        ];
        draw_controls(
            out,
            640,
            480,
            fonts,
            ramps,
            self.buttons_art.as_ref(),
            &rows,
            self.press_flash,
        );
    }

    /// Host-added aircraft page: the helicopter list on the left, the 3D
    /// portrait on the right, oracle nav chrome below. Built entirely from
    /// the shared chrome primitives - the oracle has no counterpart screen.
    fn render_aircraft(&self, out: &mut [u8], fonts: &MenuFonts, ramps: &[[u8; 24]; 9]) {
        composite_screen_art(out, self.screen_art.as_ref());
        let (ix, iy, iw, ih) = INTERIOR;
        fill_rect(out, 640, 480, ix, iy, iw, ih, INTERIOR_INDEX);
        let green = &ramps[text_color_slot(fontmgr::TextColor::Green)];
        let white = &ramps[text_color_slot(fontmgr::TextColor::White)];
        if let Some(font) = fonts.bank_index(PREFLIGHT_FONT_CLASS) {
            let title = "SELECT AIRCRAFT";
            let width = (byte_chars(title)
                .map(|byte| font.advance_width(byte))
                .sum::<i32>()
                - i32::from(font.horizontal_spacing))
            .max(0);
            draw_menu_glyph_text(out, 640, 480, font, 318 - width / 2, 72, title, green);
            for (row, name) in self
                .aircraft_rows
                .iter()
                .skip(self.aircraft_scroll)
                .take(AIRCRAFT_ROW_COUNT)
                .enumerate()
            {
                let y = AIRCRAFT_ROW_Y0 + row as i32 * AIRCRAFT_ROW_PITCH;
                let selected = self.aircraft_scroll + row == self.aircraft_index;
                if selected {
                    stroke_rect(
                        out,
                        640,
                        (
                            AIRCRAFT_ROW_X0 - 4,
                            y - 2,
                            AIRCRAFT_ROW_X1 + 4,
                            y + i32::from(font.cell_height) + 1,
                        ),
                        LOADOUT_BOX_COLOR,
                    );
                }
                draw_menu_glyph_text(
                    out,
                    640,
                    480,
                    font,
                    AIRCRAFT_ROW_X0 + 6,
                    y + 3,
                    name,
                    if selected { green } else { white },
                );
            }
        }
        if let Some(preview) = self
            .aircraft_preview
            .as_ref()
            .filter(|preview| preview.width > 0 && preview.height > 0)
        {
            let dest_x = 330;
            let dest_y = 110;
            stroke_rect(
                out,
                640,
                (
                    dest_x - 2,
                    dest_y - 2,
                    dest_x + preview.width as i32 + 1,
                    dest_y + preview.height as i32 + 1,
                ),
                LOADOUT_BOX_COLOR,
            );
            blit_sheet_plain(
                out,
                640,
                480,
                preview,
                0,
                0,
                dest_x,
                dest_y,
                preview.width as i32,
                preview.height as i32,
            );
        }
        // Nav rows: BACK white, NEXT green, ▲/▼ white whenever the list
        // can move, «/»/1X/2X meaningless here and dim.
        let aircraft_can_move = self.aircraft_rows.len() > 1;
        let rows = [
            ROW_WHITE,
            ROW_GREEN,
            if aircraft_can_move { ROW_WHITE } else { ROW_DIM },
            if aircraft_can_move { ROW_WHITE } else { ROW_DIM },
            ROW_DIM,
            ROW_DIM,
            ROW_DIM,
            ROW_DIM,
        ];
        draw_controls(
            out,
            640,
            480,
            fonts,
            ramps,
            self.buttons_art.as_ref(),
            &rows,
            self.press_flash,
        );
    }

    fn render_loadout(
        &self,
        loadout: Option<&LoadoutState>,
        mission_token: &str,
        out: &mut [u8],
        fonts: &MenuFonts,
        ramps: &[[u8; 24]; 9],
    ) {
        let _ = mission_token;
        composite_screen_art(out, self.screen_art.as_ref());
        // Oracle redraw order `004bd65a`: CC_SCRN5 backdrop → COM3_LDN
        // rect blit → the armed front-view Comanche band (BUTTNS, plain
        // copy, EFAMS-fitted only) → per-hardpoint ordnance sprites →
        // ordnance boxes/labels/count cells → nav controls.
        if let Some(art) = self.loadout_art.as_ref() {
            blit_loadout_plane(out, art);
        }
        let initialized = loadout.is_some_and(|state| state.controls_initialized());
        let show_efams = loadout.is_some_and(|state| state.show_efams());
        // Host deviation: a plan-view render of the selected airframe
        // replaces the oracle's static armed-Comanche backdrop for
        // non-Comanche types - the static artwork depicts a Comanche, so
        // it cannot back any other selection. The render is opaque and
        // sized to the artwork rectangle (80,49,476,403), so it overpaints
        // the backdrop completely. Comanche-family rows generate no
        // render: the zero-width sentinel falls through to the authentic
        // oracle artwork already blitted above, and the EFAMS-gated
        // BUTTNS band keeps its oracle fallback role there.
        if let Some(band) = self
            .loadout_band
            .as_ref()
            .filter(|band| band.width > 0 && band.height > 0)
        {
            blit_sheet_plain(
                out,
                640,
                480,
                band,
                0,
                0,
                80,
                49,
                band.width as i32,
                band.height as i32,
            );
        } else if show_efams {
            if let Some(buttons) = self.buttons_art.as_ref() {
                if buttons.width == 640 {
                    let (bx, by, bw, bh) = LOADOUT_BAND;
                    blit_sheet_plain(out, 640, 480, buttons, bx, by, bx, by, bw, bh);
                }
            }
        }
        if !initialized {
            draw_centered(out, 640, 480, "FIXED LOADOUT", 300, 1, 5);
        } else {
            let occupants = loadout.map(|state| state.hardpoint_occupants());
            // Host deviation: slot positions follow the selected airframe's
            // geometry - the oracle table for the Comanche, a synthesized
            // symmetric spread for other helicopters until per-aircraft
            // artwork exists.
            let geometry = loadout.map_or((INTERNAL_HARDPOINTS, 8), |state| state.hardpoint_geometry());
            let layout_table = cg_mission::preflight::hardpoint_layout_for(geometry.0, geometry.1);
            if let (Some(buttons), Some(occupants)) = (self.buttons_art.as_ref(), occupants) {
                for (slot, layout) in layout_table.iter().enumerate() {
                    if layout.area == cg_mission::preflight::HardpointArea::Efams && !show_efams {
                        continue;
                    }
                    let Some(family) = occupants[slot] else {
                        continue;
                    };
                    blit_sheet_keyed(
                        out,
                        640,
                        480,
                        buttons,
                        loadout_sprite_src_x(slot),
                        loadout_sprite_row(family),
                        layout.x as i32,
                        layout.y as i32,
                        24,
                        23,
                        0,
                    );
                }
                // −/+ count cells - oracle `004bd510` record pass: plain
                // 38×40 copies from the BUTTNS cell strip; the control
                // table's sign-encoded variant rows resolve `−` to row 272
                // and `+` to row 312 in the captured state.
                for (family_index, _family) in OrdnanceFamily::ALL.iter().enumerate() {
                    blit_sheet_plain(
                        out,
                        640,
                        480,
                        buttons,
                        0,
                        LOADOUT_MINUS_CELL_SRC_Y,
                        LOADOUT_MINUS_DST[family_index],
                        LOADOUT_CELL_DST_Y,
                        38,
                        40,
                    );
                    blit_sheet_plain(
                        out,
                        640,
                        480,
                        buttons,
                        38,
                        LOADOUT_PLUS_CELL_SRC_Y,
                        LOADOUT_PLUS_DST[family_index],
                        LOADOUT_CELL_DST_Y,
                        38,
                        40,
                    );
                }
            }
            for rect in LOADOUT_LABEL_BOXES
                .iter()
                .chain(LOADOUT_COUNT_BOXES.iter())
                .chain([LOADOUT_EFAMS_BOX, LOADOUT_RESET_BOX].iter())
            {
                stroke_rect(out, 640, *rect, LOADOUT_BOX_COLOR);
            }
            // Counts, labels, and the screen heading - FONTMGR centered
            // green text; the pen y carries the glyphs' y_offset already
            // (table y 364 → glyph top 366).
            if let Some(font) = fonts.bank_index(PREFLIGHT_FONT_CLASS) {
                let green = &ramps[text_color_slot(fontmgr::TextColor::Green)];
                for (family_index, family) in OrdnanceFamily::ALL.iter().enumerate() {
                    let count = loadout.map_or(0, |state| state.count(*family));
                    let value = format!("{count:02}");
                    let width = (byte_chars(&value)
                        .map(|byte| font.advance_width(byte))
                        .sum::<i32>()
                        - i32::from(font.horizontal_spacing))
                    .max(0);
                    draw_menu_glyph_text(
                        out,
                        640,
                        480,
                        font,
                        LOADOUT_COUNT_PEN_X[family_index] - width / 2,
                        388,
                        &value,
                        green,
                    );
                }
                let width = (byte_chars("Full Loadout")
                    .map(|byte| font.advance_width(byte))
                    .sum::<i32>()
                    - i32::from(font.horizontal_spacing))
                .max(0);
                draw_menu_glyph_text(
                    out,
                    640,
                    480,
                    font,
                    321 - width / 2,
                    338,
                    "Full Loadout",
                    green,
                );
            }
            for &(font_index, cx, y, label) in LOADOUT_LABELS.iter() {
                let Some(font) = fonts.bank_index(font_index) else {
                    continue;
                };
                let label = if label == "Hellfires" && self.loadout_atgm {
                    "ATGM"
                } else {
                    label
                };
                let width = (byte_chars(label)
                    .map(|byte| font.advance_width(byte))
                    .sum::<i32>()
                    - i32::from(font.horizontal_spacing))
                .max(0);
                draw_menu_glyph_text(
                    out,
                    640,
                    480,
                    font,
                    cx - width / 2,
                    y,
                    label,
                    &ramps[text_color_slot(fontmgr::TextColor::Green)],
                );
            }
        }
        // Loadout nav rows byte-matched to the oracle capture: BACK white,
        // NEXT green, «/»/▲/▼/1X/2X dim.
        let rows = [
            ROW_WHITE, ROW_GREEN, ROW_DIM, ROW_DIM, ROW_DIM, ROW_DIM, ROW_DIM, ROW_DIM,
        ];
        draw_controls(
            out,
            640,
            480,
            fonts,
            ramps,
            self.buttons_art.as_ref(),
            &rows,
            self.press_flash,
        );
    }

    fn render_loading(
        &self,
        mission_token: &str,
        out: &mut [u8],
        fonts: &MenuFonts,
        ramps: &[[u8; 24]; 9],
        chrome: &MenuChrome,
    ) {
        let _ = mission_token;
        match self.loading_backdrop.as_deref() {
            Some(backdrop) if backdrop.len() == out.len() => {
                out.copy_from_slice(backdrop);
            }
            _ => {
                composite_screen_art(out, self.screen_art.as_ref());
                let (ix, iy, iw, ih) = INTERIOR;
                fill_rect(out, 640, 480, ix, iy, iw, ih, INTERIOR_INDEX);
            }
        }
        self.render_loading_box(out, fonts, ramps, chrome);
    }

    /// The mission-loading panel is the mission `.INF` `>TEXT` block
    /// rendered through the same FONTMGR vertical-menu path the oracle
    /// uses for boxed records: every line expands with persistent
    /// font/color/justification state, `|-` lines become boxed
    /// separators, and the block's `v` layout flag bottom-anchors the
    /// measured frame at `HEIGHT - frame_h - HEIGHT>>4`. The oracle draws
    /// it over the static CMOFLUF2 splash installed by the mission-launch
    /// screen transition while assets stream in.
    fn render_loading_box(
        &self,
        out: &mut [u8],
        fonts: &MenuFonts,
        ramps: &[[u8; 24]; 9],
        chrome: &MenuChrome,
    ) {
        const WIDTH: usize = 640;
        const HEIGHT: usize = 480;
        /// Menus-mode resolution class for the 640×480 frontend - the
        /// same shift the native script-record path applies.
        const FONT_SHIFT: u8 = 1;
        let vars = MenuVars::default();
        let context = fontmgr::EscapeContext::new(&vars);
        // FONTMGR font/color/justification banks persist across the
        // block's lines, exactly like the record renderer's line walk.
        let mut font_digit = 0u8;
        let mut color = fontmgr::TextColor::White;
        let mut justification = fontmgr::justification::LEFT;
        let mut lines: Vec<LoadingLine> = Vec::new();
        for line in &self.loading_text {
            let initial_font = font_digit;
            let (line_justification, next_justification) =
                fontmgr::scan_justification(line, justification);
            let (expanded, next_font, next_color) =
                fontmgr::expand_line_with_state(line, &context, font_digit, color);
            font_digit = next_font;
            color = next_color;
            justification = next_justification;
            let empty_suppressed = !expanded.visible && expanded.plain_text().trim().is_empty();
            let empty_truncated = expanded.truncated && expanded.plain_text().trim().is_empty();
            if empty_suppressed || empty_truncated {
                continue;
            }
            lines.push(LoadingLine {
                expanded,
                initial_font_digit: initial_font,
                justification: line_justification,
            });
        }
        if lines.is_empty() {
            draw_centered(
                out,
                WIDTH as i32,
                HEIGHT as i32,
                "DOWNLOADING MISSION PARAMETERS",
                430,
                1,
                ramps[text_color_slot(fontmgr::TextColor::White)][9],
            );
            return;
        }
        // Same oracle measurement pass as the script-record renderer:
        // item width is the widest measured line plus 8, the frame
        // another 8, height the accumulated line advances plus 5.
        let fallback_measure = |line: &LoadingLine| OracleLineMeasure {
            width: line.expanded.plain_text().chars().count() as i32 * 8,
            cell_height: 16,
            baseline_offset: 12,
        };
        let measures: Vec<OracleLineMeasure> = lines
            .iter()
            .map(|line| {
                measure_menu_spans_oracle(
                    fonts,
                    &line.expanded.spans,
                    line.initial_font_digit,
                    line.expanded.separator,
                    FONT_SHIFT,
                )
                .unwrap_or_else(|| fallback_measure(line))
            })
            .collect();
        let item_area_w = measures
            .iter()
            .map(|measure| measure.width + 8)
            .max()
            .unwrap_or(8)
            .max(8);
        let text_height: i32 = measures.iter().map(|measure| measure.cell_height + 1).sum();
        let mut frame_w = item_area_w + 8;
        let frame_h = text_height + 5;
        let frame_x = {
            let limit = WIDTH as i32 - 4;
            if frame_w > limit {
                frame_w = limit - 1;
                0
            } else {
                ((limit - frame_w) + 5) / 2
            }
        };
        // The `>TEXTv` block's leading `v` bottom-anchors the frame.
        let frame_y = HEIGHT as i32 - frame_h - (HEIGHT as i32 >> 4);
        let frame = frontend_visuals::Rect::new(frame_x, frame_y, frame_w, frame_h);
        let edges = chrome.colors.frame_edges();
        frontend_visuals::draw_boxed_frame(out, WIDTH, HEIGHT, frame, edges, &chrome.darken);
        let text_left = frame.x + 4;
        let text_right = frame.x + frame.w - 4;
        let mut cumulative_y = 0i32;
        for (line, measure) in lines.iter().zip(&measures) {
            let line_top = frame.y + 3 + cumulative_y;
            if line.expanded.separator {
                if line.expanded.visible && !line.expanded.truncated {
                    frontend_visuals::draw_boxed_separator(
                        out,
                        WIDTH,
                        HEIGHT,
                        frame,
                        line_top + 2,
                        edges,
                    );
                }
                cumulative_y += measure.cell_height + 1;
                continue;
            }
            let width = measure.width;
            let x = match line.justification {
                fontmgr::justification::CENTER => ((text_left + text_right) / 2) - (width / 2),
                fontmgr::justification::RIGHT => text_right - width,
                _ => text_left,
            };
            let baseline_y = line_top + measure.baseline_offset;
            if !line.expanded.plain_text().trim().is_empty() {
                draw_menu_spans_at_baseline(
                    out,
                    WIDTH,
                    HEIGHT,
                    fonts,
                    ramps,
                    &line.expanded.spans,
                    x,
                    baseline_y,
                    FONT_SHIFT,
                );
            }
            cumulative_y += measure.cell_height + 1;
        }
    }
}

/// One expanded `>TEXT` line with the persistent FONTMGR state that
/// positioned it - the loading-screen counterpart of the script
/// interpreter's line view.
struct LoadingLine {
    expanded: fontmgr::ExpandedLine,
    initial_font_digit: u8,
    justification: u8,
}

/// Menu palette for the frontend: the hand-authored UI colors in the low
/// entries (unchanged from the prototype screens) plus a 6×6×6 RGB cube and
/// a gray ramp in the upper entries so PCX artwork - the overview color map
/// above all - nearest-remaps into visible color. The oracle instead
/// negotiates the artwork's own palette per screen; a shared cube is the
/// host approximation that keeps every menu screen on one palette.
pub fn build_menu_palette() -> Box<[[u8; 3]; 256]> {
    let mut palette = Box::new([[0u8; 3]; 256]);
    palette[0] = [0, 0, 0];
    palette[1] = [232, 232, 220];
    palette[2] = [96, 104, 96];
    palette[3] = [70, 170, 82];
    palette[4] = [230, 176, 48];
    palette[5] = [180, 52, 42];
    palette[6] = [24, 34, 28];
    palette[7] = [76, 112, 220];
    palette[8] = [228, 118, 38];
    // 9..=14: six-step gray ramp for dimmed/inactive presentation.
    for step in 0..6u8 {
        let level = 32 + step * 32;
        palette[9 + step as usize] = [level, level, level];
    }
    // 16..=231: 6×6×6 color cube.
    let levels = [0u8, 51, 102, 153, 204, 255];
    let mut index = 16usize;
    for red in levels {
        for green in levels {
            for blue in levels {
                if index > 231 {
                    break;
                }
                palette[index] = [red, green, blue];
                index += 1;
            }
        }
    }
    // 232..=255: finer grayscale tail.
    for tail in 0..24u8 {
        let level = tail * 10 + 5;
        palette[232 + tail as usize] = [level, level, level];
    }
    palette
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_mission::{JimRecord, MissionHeader};
    use cg_shell::Key;

    const NO_MOUSE: MouseState = MouseState {
        position: None,
        buttons: 0,
        press_edges: 0,
        release_edges: 0,
        wheel: (0, 0),
    };

    fn key_input(key: Key) -> InputState {
        InputState {
            pressed: Vec::new(),
            events: vec![key],
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        }
    }

    fn empty_input() -> InputState {
        InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        }
    }

    /// A real press frame carries both the edge bit and the held bit -
    /// the oracle derives press edges from the held mask versus its own
    /// previous-tick tracker, so `buttons` is the field that matters.
    fn click(x: i32, y: i32) -> MouseState {
        MouseState {
            position: Some((x, y)),
            buttons: cg_shell::mouse_button::LEFT,
            press_edges: cg_shell::mouse_button::LEFT,
            ..NO_MOUSE
        }
    }

    /// Held-button frame with no press edge - the state a held mouse
    /// button reports on ticks after the initial press.
    fn hold(x: i32, y: i32) -> MouseState {
        MouseState {
            position: Some((x, y)),
            buttons: cg_shell::mouse_button::LEFT,
            ..NO_MOUSE
        }
    }

    /// Hover frame - position only, no buttons.
    fn hover(x: i32, y: i32) -> MouseState {
        MouseState {
            position: Some((x, y)),
            ..NO_MOUSE
        }
    }

    fn jim() -> JimFile {
        JimFile {
            waypoint_records: vec![
                JimRecord {
                    class: 0x01,
                    x: 100,
                    y: 100,
                    ordinal: 0,
                },
                JimRecord {
                    class: 0x7f,
                    x: 400,
                    y: 100,
                    ordinal: 1,
                },
                JimRecord {
                    class: 0x7f,
                    x: 400,
                    y: 400,
                    ordinal: 2,
                },
            ],
            objective_records: vec![JimRecord {
                class: 0x09,
                x: 500,
                y: 500,
                ordinal: 0,
            }],
            fallback_captions: vec!["Player".into(), "One".into(), "Two".into()],
        }
    }

    fn header(gate: i32) -> MissionHeader {
        MissionHeader {
            terrain_camo: String::new(),
            color_map: String::new(),
            elevation_map: String::new(),
            character_map: String::new(),
            char_displacement: String::new(),
            char_shader: String::new(),
            char_color: String::new(),
            cloud_layer: String::new(),
            sky_gradient: String::new(),
            sun_object: String::new(),
            star_field: String::new(),
            sun_slope: 0,
            lowest_elevation: 0,
            cloud_layer_feet: 0,
            terrain_scale_bits: 0,
            gamma: 0,
            saturation: 0,
            rgb: [0; 3],
            cannon_rounds: 0,
            rockets: 44,
            stingers: 2,
            hellfire: 2,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            line_of_sight: false,
            line_of_sight_byte: 0,
            show_efams: true,
            music: String::new(),
            mission_type: 0,
            copilot: false,
            copilot_byte: 0,
            ideal_altitude: 0,
            magic_pal: 0,
            obj_weight: 0,
            snowfall: 0,
            fixed_loadout_suppression: gate,
        }
    }

    fn ord() -> OrdFile {
        cg_mission::parse_ord(
            "|0|g|.CAMPAIGN ONE\n|x|-\n|<First body line\n|/|<Second page line\n>>>>\nBridge\n<<<<\nmap.pcx\nPlayer\n",
        )
        .expect("synthetic ORD")
    }

    fn flow() -> PreflightFlow {
        PreflightFlow::new(Some(&ord()), vec!["LOADING".to_string()], None)
    }

    fn mono_font() -> FntFont {
        let mut data = vec![0u8; 8 + 256 * 4];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 1;
        data[5] = 7;
        data[6] = 1;
        data[7] = 3;
        let entry_at = 8 + b'A' as usize * 4;
        let offset = (8 + 256 * 4) as u32;
        data[entry_at..entry_at + 4].copy_from_slice(&((offset << 8) | 3).to_le_bytes());
        data.extend_from_slice(&[1, 3, 0b1011_1010, 0]);
        cg_asset::parse_fnt(&data).expect("synthetic mono font")
    }

    /// Render the briefing page once so DAT_004bc321's host stand-in -
    /// `briefing_overflow_flag` - reflects what the oracle's last redraw
    /// left behind. Empty VFS fonts fall back to the (13,6,2) metrics.
    fn render_briefing_once(flow: &mut PreflightFlow) {
        let mut out = vec![0u8; 640 * 480];
        let palette = build_menu_palette();
        let matcher = frontend_visuals::MenuPaletteMatcher::new(&palette);
        let chrome = MenuChrome::new(&palette, &matcher);
        let fonts = crate::menu_app::MenuFonts::load(&mut cg_asset::Vfs::new());
        let ramps = crate::menu_app::menu_text_ramps(&matcher);
        flow.render(None, None, None, "C1M1", &mut out, &chrome, &fonts, &ramps);
    }

    #[test]
    fn briefing_page_forward_follows_the_rendered_overflow_flag() {
        // Oracle PageForward (004bda1b) fires only while the last redraw's
        // overflow byte DAT_004bc321 is set - there is no precomputed page
        // count. Under the fallback metrics ~28 lines fit a page, so a
        // 40-line briefing overflows page 0 exactly once.
        let mut ord_record = ord();
        ord_record.briefing = (0..40)
            .map(|line_index| format!("line {line_index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut flow = PreflightFlow::new(Some(&ord_record), vec![], None);
        render_briefing_once(&mut flow);
        assert!(flow.briefing_overflow_flag.get());
        flow.update(None, None, &key_input(Key::PageDown), &NO_MOUSE);
        assert_eq!(flow.briefing_page, 1);
        // Page 1 holds the remaining lines - no overflow, no further
        // PageForward, exactly like the oracle's exhausted stack.
        render_briefing_once(&mut flow);
        assert!(!flow.briefing_overflow_flag.get());
        flow.update(None, None, &key_input(Key::PageDown), &NO_MOUSE);
        assert_eq!(flow.briefing_page, 1);
        flow.update(None, None, &key_input(Key::PageUp), &NO_MOUSE);
        assert_eq!(flow.briefing_page, 0);
    }

    #[test]
    fn briefing_page_forward_is_inert_before_the_first_render() {
        // The overflow byte starts clear: until a briefing redraw runs,
        // PageForward cannot advance - matching the oracle where the flag
        // only exists after the first box-text pass.
        let mut flow = flow();
        flow.update(None, None, &key_input(Key::PageDown), &NO_MOUSE);
        assert_eq!(flow.briefing_page, 0);
    }

    #[test]
    fn map_pan_centers_on_the_selected_record_through_the_panel_clip() {
        let player = cg_mission::JimRecord {
            class: 0x01,
            x: 2912,
            y: 1745,
            ordinal: 0,
        };
        // C1M1 record 0: oracle pan init `004bde50` uses the panel-activate
        // clip (119,52)-(519,452), so pan = rec − 200 per axis - (2712,1545)
        // which the oracle framebuffer confirms as wrap origin (151,7)
        // after the edge-run counts (1,2) come off modulo 512.
        assert_eq!(map_pan_offset(&player), (2712, 1545));
        assert_eq!((2712 - 1) % 512, 151);
        assert_eq!((1545 - 2) % 512, 7);
    }

    #[test]
    fn briefing_next_installs_the_map_page_and_pagedown_walks_pages() {
        let mut flow = flow();
        assert_eq!(flow.page, PreflightPage::Briefing);
        // The synthetic briefing fits one page, so arm the overflow stand-in
        // directly - this test exercises the page-walk mechanics, not the
        // render-derived gate covered above.
        flow.briefing_overflow_flag.set(true);
        // Oracle root table: the ▼ record (PgDn/Numpad3) advances the
        // briefing page-top stack; NEXT (Enter) installs the map subpage
        // unconditionally - it does not page the briefing first.
        assert_eq!(
            flow.update(None, None, &key_input(Key::PageDown), &NO_MOUSE),
            PreflightOutcome::None
        );
        assert_eq!(flow.briefing_page, 1);
        flow.update(None, None, &key_input(Key::PageUp), &NO_MOUSE);
        assert_eq!(flow.briefing_page, 0);
        flow.update(None, None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Map);
    }

    #[test]
    fn map_next_reaches_loadout_or_launches_past_the_fixed_gate() {
        let mut flow = flow();
        let mut loadout = LoadoutState::from_mission_header(&header(0));
        flow.page = PreflightPage::Map;
        flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Loadout);
        // Enter on the loadout page is the NEXT record - the launch path.
        flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Loading);
        let mut outcome = PreflightOutcome::None;
        for _ in 0..LOADING_TICKS {
            outcome = flow.update(None, None, &empty_input(), &NO_MOUSE);
        }
        assert_eq!(outcome, PreflightOutcome::Launch);

        // The fixed-loadout gate byte (header line 34) skips the loadout
        // subpage entirely - NEXT exits the modal like 004bd0dc.
        let mut flow = PreflightFlow::new(Some(&ord()), vec![], None);
        let mut gated = LoadoutState::from_mission_header(&header(1));
        assert!(!gated.controls_initialized());
        flow.page = PreflightPage::Map;
        flow.update(Some(&mut gated), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Loading);
    }

    #[test]
    fn disabled_loading_interstitial_completes_the_loadout_immediately() {
        let mut flow = flow();
        let mut loadout = LoadoutState::from_mission_header(&header(0));
        flow.loading_interstitial = false;
        flow.page = PreflightPage::Loadout;

        let outcome = flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);

        assert_eq!(outcome, PreflightOutcome::Launch);
        assert_eq!(flow.page, PreflightPage::Loadout);
        assert_eq!(flow.loading_ticks, 0);
    }

    #[test]
    fn loading_renders_the_inf_text_block_as_a_bottom_anchored_boxed_panel() {
        // The mission `.INF` `>TEXT` block renders through the same FONTMGR
        // vertical-menu path as boxed script records: persistent
        // font/color/justification state, `|-` boxed separators, and the
        // `v` flag's bottom anchor at HEIGHT - frame_h - HEIGHT>>4.
        let loading_text = vec![
            "|.|1|wFort Rucker".to_string(),
            "|l|-".to_string(),
            "|<|0|lWelcome to Fort Rucker. Your career as a Comanche".to_string(),
            "pilot begins here. Glad to have you with us.".to_string(),
            "|l|-".to_string(),
            "|.|1|wDownloading Mission Parameters...".to_string(),
        ];
        let mut flow = PreflightFlow::new(Some(&ord()), loading_text, None);
        flow.page = PreflightPage::Loading;
        let mut out = vec![0u8; 640 * 480];
        let palette = build_menu_palette();
        let matcher = frontend_visuals::MenuPaletteMatcher::new(&palette);
        let chrome = MenuChrome::new(&palette, &matcher);
        let fonts = crate::menu_app::MenuFonts::load(&mut cg_asset::Vfs::new());
        let ramps = crate::menu_app::menu_text_ramps(&matcher);
        flow.render(None, None, None, "C1M1", &mut out, &chrome, &fonts, &ramps);
        let edges = chrome.colors.frame_edges();
        // Empty-VFS fonts take the fallback metrics: text lines measure
        // (width=chars*8, cell 16), separators (cell 6). text_height is
        // 4*17 + 2*7 = 82, frame_h = 87, bottom-anchored at
        // 480 - 87 - 30 = 363 with the bottom edge on y449 and the
        // zeroed drop line on y450 - the retail capture's geometry.
        let run = |y: usize, color: u8| -> usize {
            (0..640).filter(|&x| out[y * 640 + x] == color).count()
        };
        assert!(run(363, edges.light) > 300, "top frame edge");
        assert!(run(449, edges.dark) > 300, "bottom frame edge");
        assert!(run(450, 0) > 300, "drop line");
        // Each `|-` separator is the boxed three-row bevel: dark, black,
        // light - first at y385-387, second at y426-428.
        for y in [385usize, 426] {
            assert!(run(y, edges.dark) > 300, "separator dark row {y}");
            assert!(run(y + 1, 0) > 300, "separator black row {}", y + 1);
            assert!(
                run(y + 2, edges.light) > 300,
                "separator light row {}",
                y + 2
            );
        }
        // Glyph ink needs real FNT banks, which the empty test VFS lacks;
        // the retail-font render is covered by the debug-menu capture.
    }

    #[test]
    fn escape_chains_back_through_the_subpages() {
        let mut flow = flow();
        flow.page = PreflightPage::Loadout;
        // Loadout BACK shares the briefing NEXT callback: it installs the
        // map subpage.
        flow.update(None, None, &key_input(Key::Escape), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Map);
        flow.update(None, None, &key_input(Key::Escape), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Briefing);
        // Briefing BACK always exits the modal, even off the first page.
        flow.briefing_page = 1;
        assert_eq!(
            flow.update(None, None, &key_input(Key::Escape), &NO_MOUSE),
            PreflightOutcome::ExitPreflight
        );
    }

    #[test]
    fn aircraft_page_sits_between_map_and_loadout_when_rows_exist() {
        let mut flow = flow();
        let mut loadout = LoadoutState::from_mission_header(&header(0));
        flow.aircraft_rows = vec!["RAH-66 Comanche".to_string(), "AH-64D Apache".to_string()];
        flow.page = PreflightPage::Map;
        // Map NEXT installs the aircraft page rather than the loadout.
        flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Aircraft);
        // Arrow-down moves the selection and invalidates the portrait.
        flow.aircraft_preview = Some(MapArt {
            width: 0,
            height: 0,
            pixels: Vec::new(),
            plane: None,
        });
        flow.update(Some(&mut loadout), None, &key_input(Key::ArrowDown), &NO_MOUSE);
        assert_eq!(flow.aircraft_index, 1);
        assert!(flow.aircraft_preview.is_none());
        // Arrow-down wraps from the last row to the first, and arrow-up
        // wraps from the first row to the last.
        flow.update(Some(&mut loadout), None, &key_input(Key::ArrowDown), &NO_MOUSE);
        assert_eq!(flow.aircraft_index, 0);
        flow.update(Some(&mut loadout), None, &key_input(Key::ArrowUp), &NO_MOUSE);
        assert_eq!(flow.aircraft_index, 1);
        flow.update(Some(&mut loadout), None, &key_input(Key::ArrowUp), &NO_MOUSE);
        assert_eq!(flow.aircraft_index, 0);
        // A row click picks directly; a click below the list hits nothing.
        flow.update(Some(&mut loadout), None, &empty_input(), &click(150, 120 + 24 + 4));
        assert_eq!(flow.aircraft_index, 1);
        // NEXT continues to the loadout; the loadout BACK returns here.
        flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Loadout);
        flow.update(Some(&mut loadout), None, &key_input(Key::Escape), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Aircraft);
        // Aircraft BACK returns to the map page.
        flow.update(Some(&mut loadout), None, &key_input(Key::Escape), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Map);
    }

    #[test]
    fn aircraft_list_scrolls_to_reach_rows_beyond_the_window() {
        let mut flow = flow();
        let mut loadout = LoadoutState::from_mission_header(&header(0));
        // Sixteen rows: three beyond the thirteen-row visible window.
        flow.aircraft_rows = (0..16).map(|row| format!("Row {row}")).collect();
        flow.page = PreflightPage::Aircraft;
        // Walking down the full list reaches the final row; the window
        // follows one step at a time once the selection crosses the edge.
        for _ in 0..15 {
            flow.update(Some(&mut loadout), None, &key_input(Key::ArrowDown), &NO_MOUSE);
        }
        assert_eq!(flow.aircraft_index, 15);
        assert_eq!(flow.aircraft_scroll, 15 + 1 - AIRCRAFT_ROW_COUNT);
        // Wrap-around back to row zero resets the window to the top.
        flow.update(Some(&mut loadout), None, &key_input(Key::ArrowDown), &NO_MOUSE);
        assert_eq!(flow.aircraft_index, 0);
        assert_eq!(flow.aircraft_scroll, 0);
        // Arrow-up wrap lands on the last row with the window at its
        // deepest position.
        flow.update(Some(&mut loadout), None, &key_input(Key::ArrowUp), &NO_MOUSE);
        assert_eq!(flow.aircraft_index, 15);
        assert_eq!(flow.aircraft_scroll, 3);
        // A mouse click on a visible window slot resolves through the
        // scroll offset: window row zero is registry row 3 here.
        flow.update(Some(&mut loadout), None, &empty_input(), &click(150, 120 + 4));
        assert_eq!(flow.aircraft_index, 3);
    }

    #[test]
    fn aircraft_page_collapses_for_single_row_or_disabled_selection() {
        let mut flow = flow();
        let mut loadout = LoadoutState::from_mission_header(&header(0));
        flow.page = PreflightPage::Map;
        // One-row registry (Comanche only): the oracle chain is preserved.
        flow.aircraft_rows = vec!["RAH-66 Comanche".to_string()];
        flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Loadout);
        // Disabled selection (multiplayer loadout editor) collapses the
        // page even with multiple rows, in both directions.
        flow.aircraft_rows.push("AH-64D Apache".to_string());
        flow.aircraft_enabled = false;
        flow.page = PreflightPage::Map;
        flow.update(Some(&mut loadout), None, &key_input(Key::Enter), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Loadout);
        flow.update(Some(&mut loadout), None, &key_input(Key::Escape), &NO_MOUSE);
        assert_eq!(flow.page, PreflightPage::Map);
    }

    #[test]
    fn map_record_selection_keys_are_clamped_not_wrapped() {
        let mut flow = flow();
        let jim = jim();
        flow.page = PreflightPage::Map;
        // Index space counts the sentinel: 3 waypoints + sentinel + 1
        // objective → max index = 4 (the objective record at 3+1).
        for _ in 0..6 {
            flow.update(None, Some(&jim), &key_input(Key::PageDown), &NO_MOUSE);
        }
        assert_eq!(flow.map_selected, 4);
        flow.update(None, Some(&jim), &key_input(Key::End), &NO_MOUSE);
        assert_eq!(flow.map_selected, 4);
        flow.update(None, Some(&jim), &key_input(Key::Home), &NO_MOUSE);
        assert_eq!(flow.map_selected, 0);
        for _ in 0..3 {
            flow.update(None, Some(&jim), &key_input(Key::PageUp), &NO_MOUSE);
        }
        assert_eq!(flow.map_selected, 0);
    }

    #[test]
    fn map_click_picks_the_nearest_record_within_the_oracle_radius() {
        let mut flow = flow();
        let jim = jim();
        flow.page = PreflightPage::Map;
        // Pan world origin sits directly on record 1 (400,100) at 1X zoom,
        // so the clip-origin pixel maps onto the record exactly.
        flow.map_pan = (300, 0);
        // (180,149) is map-interior (outside the 20px strips) and maps to
        // world (400,100) = record 1 at 1X.
        flow.update(None, Some(&jim), &empty_input(), &click(180, 149));
        assert_eq!(flow.map_selected, 1);
        // A click far from every marker misses: selection stays put.
        flow.map_pan = (-4000, -4000);
        flow.update(None, Some(&jim), &empty_input(), &click(180, 149));
        assert_eq!(flow.map_selected, 1);
        // The pick record's +0x11=0xff byte arms the 5-tick press latch,
        // which suppresses the auto-pan block - let it decay.
        for _ in 0..6 {
            flow.update(None, Some(&jim), &empty_input(), &NO_MOUSE);
        }
        // The edge strips claim clicks before the pick record: (80,49) is
        // inside the top strip and pans rather than selecting.
        flow.map_pan = (300, 0);
        flow.update(None, Some(&jim), &empty_input(), &click(80, 49));
        assert_eq!(flow.map_pan.1, -16);
    }

    #[test]
    fn edge_strips_nudge_once_then_the_recenter_reclaims_the_pan() {
        let mut flow = flow();
        let jim = jim();
        flow.page = PreflightPage::Map;
        flow.map_pan_inited = true;
        flow.map_pan = (100, 100);
        // Right-arrow nudges one pan-step frame: vel = +16, applied once.
        flow.update(None, Some(&jim), &key_input(Key::ArrowRight), &NO_MOUSE);
        assert_eq!(flow.map_pan, (116, 100));
        // The next idle tick recomputes the recenter velocity: selected
        // record 0 (100,100) centers at pan (−138,−101), so vel = (−8,−6)
        // for 30 ticks - integer truncation leaves (−124,−80).
        for _ in 0..31 {
            flow.update(None, Some(&jim), &empty_input(), &NO_MOUSE);
        }
        assert_eq!(flow.map_pan, (-124, -80));
        // The next recompute sees distance < the divisor → zero velocity.
        for _ in 0..3 {
            flow.update(None, Some(&jim), &empty_input(), &NO_MOUSE);
        }
        assert_eq!(flow.map_pan, (-124, -80));
    }

    #[test]
    fn free_pan_holds_the_pan_until_the_selection_moves() {
        let mut flow = flow();
        flow.free_pan = true;
        let jim = jim();
        flow.page = PreflightPage::Map;
        flow.map_pan_inited = true;
        flow.map_pan = (100, 100);
        // ArrowRight nudges one pan-step frame: +16 applied once, then
        // the pan holds - the oracle idle recenter is suppressed.
        flow.update(None, Some(&jim), &key_input(Key::ArrowRight), &NO_MOUSE);
        assert_eq!(flow.map_pan, (116, 100));
        for _ in 0..40 {
            flow.update(None, Some(&jim), &empty_input(), &NO_MOUSE);
        }
        assert_eq!(
            flow.map_pan,
            (116, 100),
            "free pan must not drift back to the selected record"
        );
        // PgDn selects record 1 (400,100): free-pan re-aims the recenter
        // on the selection change, gliding pan toward (162,-101).
        flow.update(None, Some(&jim), &key_input(Key::PageDown), &NO_MOUSE);
        for _ in 0..35 {
            flow.update(None, Some(&jim), &empty_input(), &NO_MOUSE);
        }
        assert!(flow.map_pan.0 > 116, "pan glides toward the new record x");
        assert!(flow.map_pan.1 < 100, "pan glides toward the new record y");
    }

    #[test]
    fn zoom_toggle_shifts_pan_by_quartered_interior_extents() {
        let mut flow = flow();
        let jim = jim();
        flow.page = PreflightPage::Map;
        flow.map_pan = (0, 0);
        // '2' (and the NumpadAdd record) selects 2X: pan += (+119, +100).
        flow.update(None, Some(&jim), &key_input(Key::Digit2), &NO_MOUSE);
        assert_eq!(flow.map_zoom, 1);
        assert_eq!(flow.map_pan, (119, 100));
        flow.update(None, Some(&jim), &key_input(Key::Digit1), &NO_MOUSE);
        assert_eq!(flow.map_zoom, 0);
        assert_eq!(flow.map_pan, (0, 0));
    }

    #[test]
    fn ordnance_cells_and_hotkeys_match_the_loadout_control_table() {
        let mut flow = flow();
        let mut loadout = LoadoutState::from_mission_header(&header(0));
        flow.page = PreflightPage::Loadout;
        // The six ± cells are mouse-only records (key 0xffff). C1M1-style
        // defaults fill every hardpoint, so the increment cells start
        // disabled (dword[7] sign) - the − cell must free a slot first.
        let before = loadout.count(OrdnanceFamily::Rockets);
        flow.update(Some(&mut loadout), None, &empty_input(), &click(502, 390));
        assert_eq!(loadout.count(OrdnanceFamily::Rockets), before);
        flow.update(Some(&mut loadout), None, &empty_input(), &click(400, 390));
        assert_eq!(loadout.count(OrdnanceFamily::Rockets), before - 4);
        flow.update(Some(&mut loadout), None, &empty_input(), &click(502, 390));
        assert_eq!(loadout.count(OrdnanceFamily::Rockets), before);
        // 'E' toggles the EFAMS boundary; 'R' runs the reset callback.
        flow.update(Some(&mut loadout), None, &key_input(Key::KeyE), &NO_MOUSE);
        assert!(!loadout.show_efams());
        flow.update(Some(&mut loadout), None, &key_input(Key::KeyR), &NO_MOUSE);
        assert_eq!(
            loadout.count(OrdnanceFamily::Rockets),
            loadout.target(OrdnanceFamily::Rockets)
        );
        assert!(loadout.show_efams());
        // Arrow keys dispatch no loadout record - the page is mouse- and
        // hotkey-driven like the oracle's table.
        flow.update(
            Some(&mut loadout),
            None,
            &key_input(Key::ArrowDown),
            &NO_MOUSE,
        );
        assert_eq!(flow.page, PreflightPage::Loadout);
        // Disabled d7 records never dispatch: PgUp/PgDn are sign-set on
        // this subpage and do nothing.
        flow.update(
            Some(&mut loadout),
            None,
            &key_input(Key::PageDown),
            &NO_MOUSE,
        );
        assert_eq!(flow.page, PreflightPage::Loadout);
    }

    #[test]
    fn button_clicks_dispatch_through_the_hit_rects() {
        let mut flow = flow();
        assert_eq!(flow.page, PreflightPage::Briefing);
        // NEXT rect (585,388)-(623,428) press edge installs the map page.
        flow.update(None, None, &empty_input(), &click(600, 400));
        assert_eq!(flow.page, PreflightPage::Map);
        // BACK rect on the map page returns to the briefing.
        flow.update(None, None, &empty_input(), &click(600, 320));
        assert_eq!(flow.page, PreflightPage::Briefing);
        // A click outside every rect dispatches nothing.
        flow.update(None, None, &empty_input(), &click(320, 100));
        assert_eq!(flow.page, PreflightPage::Briefing);
        // Held-button repeats do not re-dispatch: only the press edge does.
        let held = MouseState {
            position: Some((600, 400)),
            buttons: cg_shell::mouse_button::LEFT,
            ..NO_MOUSE
        };
        flow.update(None, None, &empty_input(), &held);
        assert_eq!(flow.page, PreflightPage::Briefing);
    }

    #[test]
    fn render_paths_do_not_panic_with_or_without_data() {
        let mut out = vec![0u8; 640 * 480];
        let palette = build_menu_palette();
        let matcher = frontend_visuals::MenuPaletteMatcher::new(&palette);
        let chrome = MenuChrome::new(&palette, &matcher);
        let fonts = crate::menu_app::MenuFonts::load(&mut cg_asset::Vfs::new());
        let ramps = crate::menu_app::menu_text_ramps(&matcher);
        let loadout = LoadoutState::from_mission_header(&header(0));
        let ord_file = ord();
        for page in [
            PreflightPage::Briefing,
            PreflightPage::Map,
            PreflightPage::Aircraft,
            PreflightPage::Loadout,
            PreflightPage::Loading,
        ] {
            let mut flow = flow();
            flow.page = page;
            flow.render(
                Some(&loadout),
                Some(&ord_file),
                None,
                "C1M1",
                &mut out,
                &chrome,
                &fonts,
                &ramps,
            );
            flow.render(None, None, None, "C1M1", &mut out, &chrome, &fonts, &ramps);
        }
    }

    #[test]
    fn held_edge_strip_refires_the_pan_every_tick() {
        let mut flow = flow();
        let jim = jim();
        flow.page = PreflightPage::Map;
        flow.map_pan_inited = true;
        flow.map_pan = (0, 0);
        // Press inside the top strip (80,49)-(556,69): one 16-unit nudge.
        flow.update(None, Some(&jim), &empty_input(), &click(200, 60));
        assert_eq!(flow.map_pan.1, -16);
        // While the button stays held the oracle's +0x11=0 record byte
        // clears the button tracker, manufacturing a fresh press edge
        // every tick - the strip pans continuously instead of snapping
        // back under the cursor.
        for _ in 0..3 {
            flow.update(None, Some(&jim), &empty_input(), &hold(200, 60));
        }
        assert_eq!(flow.map_pan.1, -64);
        // Release: the countdown runs out and the recenter reclaims the
        // pan toward the standing selection (record 0 targets (−138,−101)).
        for _ in 0..10 {
            flow.update(None, Some(&jim), &empty_input(), &hover(200, 60));
        }
        assert!(flow.map_pan.1 < -64);
    }

    #[test]
    fn held_non_strip_record_does_not_refire() {
        let mut flow = flow();
        // Press NEXT (585,388)-(623,428) on the briefing page → map.
        flow.update(None, None, &empty_input(), &click(600, 400));
        assert_eq!(flow.page, PreflightPage::Map);
        // Holding the same rect on the map page is still a held NEXT -
        // +0x11=0xff keeps the tracker armed, so no refire: the page
        // stays put instead of walking on to the loadout.
        for _ in 0..4 {
            flow.update(None, None, &empty_input(), &hold(600, 400));
        }
        assert_eq!(flow.page, PreflightPage::Map);
    }

    #[test]
    fn map_caption_uses_the_runtime_resolved_white_pen() {
        let font = mono_font();
        let mut out = vec![0u8; 640 * 480];
        draw_map_caption(&mut out, &font, "A", 0x5a);
        assert_eq!(out[445 * 640 + 317], 0x5a);
    }

    #[test]
    fn direction_arrow_uses_postinit_opaque_cells() {
        let mut out = vec![0u8; 640 * 480];
        draw_cursor(&mut out, 640, 480, 200, 200, 1, 0x5a);
        assert_eq!(out[207 * 640 + 196], 0x5a);
    }

    #[test]
    fn software_cursor_draws_in_bright_white() {
        let mut out = vec![0u8; 640 * 480];
        let palette = build_menu_palette();
        let matcher = frontend_visuals::MenuPaletteMatcher::new(&palette);
        let chrome = MenuChrome::new(&palette, &matcher);
        let fonts = crate::menu_app::MenuFonts::load(&mut cg_asset::Vfs::new());
        let ramps = crate::menu_app::menu_text_ramps(&matcher);
        let mut flow = flow();
        flow.page = PreflightPage::Loadout;
        flow.update(None, None, &empty_input(), &hover(200, 200));
        flow.render(None, None, None, "C1M1", &mut out, &chrome, &fonts, &ramps);
        assert_eq!(
            out[192 * 640 + 202],
            chrome.colors.indices[frontend_visuals::scheme_entry::WHITE_BRIGHT]
        );
    }

    #[test]
    fn hovered_record_selects_the_oracle_cursor_variant() {
        let mut flow = flow();
        flow.page = PreflightPage::Map;
        // The four edge strips select direction-arrow variants (record
        // byte +0x12); everything else on the page is the crosshair.
        flow.update(None, None, &empty_input(), &hover(200, 60));
        assert_eq!(flow.cursor_variant, 1);
        flow.update(None, None, &empty_input(), &hover(90, 200));
        assert_eq!(flow.cursor_variant, 3);
        flow.update(None, None, &empty_input(), &hover(200, 445));
        assert_eq!(flow.cursor_variant, 2);
        flow.update(None, None, &empty_input(), &hover(545, 200));
        assert_eq!(flow.cursor_variant, 4);
        flow.update(None, None, &empty_input(), &hover(200, 200));
        assert_eq!(flow.cursor_variant, 0);
        flow.update(None, None, &empty_input(), &hover(600, 400));
        assert_eq!(flow.cursor_variant, 0);
        flow.update(None, None, &empty_input(), &hover(10, 470));
        assert_eq!(flow.cursor_variant, 0);
        // Briefing page has no strip records - all crosshair.
        flow.page = PreflightPage::Briefing;
        flow.update(None, None, &empty_input(), &hover(200, 60));
        assert_eq!(flow.cursor_variant, 0);
    }

    #[test]
    fn activation_zeroes_the_pan_countdown_before_the_callback() {
        let mut flow = flow();
        let jim = jim();
        flow.page = PreflightPage::Map;
        flow.map_pan_inited = true;
        flow.map_pan = (0, 0);
        // Mid-flight stale motion: with the countdown live the velocity
        // would keep applying the old aim for ten more ticks.
        flow.map_vel = (5, 5);
        flow.map_pan_ticks = 10;
        // A key activation zeroes DAT_004bc320 first - the armed latch
        // suppresses this tick's pan block, so neither countdown nor pan
        // moves; the recenter re-aims only after the latch decays.
        flow.update(None, Some(&jim), &key_input(Key::PageDown), &NO_MOUSE);
        assert_eq!(flow.map_selected, 1);
        assert_eq!(flow.map_pan_ticks, 0);
        assert_eq!(flow.map_pan, (0, 0));
        // Once the 5-tick latch decays the redraw re-aims at record 1
        // (400,100) → recenter target (162,−101).
        for _ in 0..6 {
            flow.update(None, Some(&jim), &empty_input(), &NO_MOUSE);
        }
        assert!(flow.map_pan.0 > 0 && flow.map_pan.1 < 0);
    }
}
