//! BAR0 - the in-mission escape-menu overlay.
//!
//! Byte-decoded context (menu-flow-spec §6): ESC in mission invokes
//! `in_game_escape_menu` 004b72c2. On entry the oracle saves screen/palette
//! state, installs the translucent shadow frame style, and runs the MNU bar
//! menu `BAR0` horizontally across the top. The bar is a row of category
//! cells - Game/Control/Options/Detail/Video/(Edit) - whose activation drops
//! the category's vertical submenu (BAR1/BAR3/BAR4/BAR2/BAR6/BAR5). The sim
//! keeps advancing and rendering behind the translucent menus; BAR0 captures
//! player input but is not the sim-freeze control.
//!
//! This module implements the oracle category-bar structure with the
//! single-player functional subset of the submenus:
//!
//! - GAME (BAR1): Exit Menu~_ESC · Restart Mission~RMIS · Mission
//!   Playback~REVP · Takeover Playback~TAKE · About~ABOU · End Mission~ABRT ·
//!   Disconnect~DISC (multiplayer only) · Exit Game~EXIT. REVP and TAKE use
//!   the oracle idiom of conditional line visibility: REVP needs recording
//!   payload, TAKE needs active playback.
//! - OPTIONS (BAR4): the flight-model selector and pilot-assist toggles,
//!   written live into the running sim's tuning exactly as the oracle menu
//!   writes variables I/Q mid-mission. HMD help labels and the full-screen
//!   target window are absent until those subsystems land.
//! - CONTROL (BAR3): the axis reverses, fantail mixing, and cyclic limit -
//!   the reverse rows write the keybind inversion flags live; mixing and
//!   cyclic limit are oracle configuration bits Q.0/Q.1. Joystick select,
//!   throttle/pedal enables, and hat-switch mode land with the device layer.
//!
//! - DETAIL (BAR2): the oracle's `|Y.4` blade-visibility row and three
//!   persisted volume rows plus host-only source-category trims. Clouds,
//!   object quality, terrain detail/resolution, and foreground detail rows
//!   remain expansion points pending renderer plumbing.
//! - VIDEO (BAR6): the oracle's live `|Y.0` Full Screen toggle and `|L+6`
//!   cyclic gamma row, plus the resolution row - the oracle's `|Z=n`
//!   variable write that rebuilds the framebuffer/cockpit allocations
//!   mid-flight and persists the chosen geometry. A host-only Renderer row
//!   cycles CPU Original, CPU Enhanced, and GPU presentation live and
//!   persists the same `[enhancements] renderer` preference as the frontend
//!   Video page.
//!   Host-only terrain/object distance rows mirror the frontend Video
//!   enhancement levels and apply their presentation-only visibility scaling
//!   immediately.
//! - EDIT (BAR5): SMIS/SWIN/EASY behind the preference `X` bit.
//! - CHEATS (host-only, no oracle BAR0 cell): quick-use rows applying the
//!   oracle's typed fixed-phrase cheats by command tag. Activating a row is
//!   identical to typing the phrase into the chat/cheat line - the cheat
//!   counter increments and mission scoring is invalidated. Each row's
//!   state column shows the typed phrase as reference text.
//!
//! Interaction keeps the oracle's activation epilogue - dispatching the
//! highlighted row token, arming the one-frame inverted flash
//! (`DAT_00413d5c`), and sounding the `0xd280` blip - while the host adds a
//! two-level keyboard focus on top of the oracle's always-dropped submenu:
//! the category bar owns horizontal navigation, and entering a submenu row
//! makes horizontal input adjust that row's value instead of changing
//! tabs. Up from the first row returns focus to the bar; down or Enter
//! re-enters the remembered row, while Up on the bar jumps to the
//! submenu's last row. Escape still dispatches `_ESC`, closing the whole
//! menu rather than collapsing a submenu first. Activation arms the
//! one-frame inverted flash (`DAT_00413d5c`) the next highlight draw
//! consumes. As in the oracle, the bar cells and submenu rows are
//! mouse-clickable: the shell's `0x210` press edge hit-tests the control
//! records captured at draw time and takes the identical activation path.
//!
//! The BAR1 `ABOU` row opens the oracle's modal about-screen loop inside
//! the menu frame; it is owned by the overlay and closes on any key press
//! or click. Directional rows honor the oracle's two activation
//! directions directly: item-focus Left/Right plus the physical
//! Minus/NumpadSubtract and NumpadAdd/Equal keys drive `-`/`+` cyclic
//! writes. A gamepad splits the horizontal pair by physical input instead
//! of focus level: the configured shoulder bindings step the category bar
//! while the D-pad's left/right edges stay on the highlighted row's value.
//!
//! Oracle inventory gaps that remain: BAR6's `640x480 Menus` frontend
//! variable, the BAR5 recording tokens (RECL/RECP/RECI/RECW), ECLR's
//! object-table wipe cascade, JOYC's joystick recalibration, and the
//! dispatcher's frontend-internal tokens MAIN/MEOW/SMNU which no
//! in-mission row carries.

use crate::audio::SfxCategory;
use crate::fontmgr;
use crate::frontend_visuals::{self, Rect};
use crate::input;
use crate::mission_objects::render_distance_level_label;
use cg_core::config::{MENU_DECREMENT, MENU_INCREMENT};
use cg_core::{
    Keybinds, MENU_ACCEPT, MENU_BACK, MENU_DOWN, MENU_LEFT, MENU_RIGHT, MENU_UP, MISSION_EXIT,
};
use cg_shell::InputState;

/// What the overlay resolved on this input quantum. The host performs the
/// transition or tuning write; the overlay itself owns only menu state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseCommand {
    /// Nothing resolved; the overlay stays open.
    None,
    /// `_ESC` - close the overlay and restore ordinary player input.
    Resume,
    /// `RMIS` - restart the current mission.
    Restart,
    /// `REVP` - restart the current mission into state-6 playback of the
    /// in-memory recording, leaving camera control live.
    MissionPlayback,
    /// `TAKE` - truncate active playback at the current input generation and
    /// continue flying/recording without a mission restart.
    TakeoverPlayback,
    /// `ABRT` - end mission: the oracle injects command tag 0x0f (0x0e when
    /// already in debrief) through the control frame and returns to the
    /// mission so the normal end-of-mission flow runs. It is NOT an
    /// immediate teardown.
    EndMission,
    /// `DISC` - multiplayer-only disconnect row. The session sends the
    /// protocol EXIT frame and unwinds exactly like `ExitGame`.
    Disconnect,
    /// `EXIT` - quit the game immediately.
    ExitGame,
    /// BAR4 flight-model selector - oracle menu variable `I`, toggling
    /// Easy/Advanced live.
    ToggleFlightModel,
    /// BAR4 hover-hold assist - oracle configuration bit Q.4 / 0x10.
    ToggleHoverHold,
    /// BAR4 vertical-stabilizer assist - oracle configuration bit Q.5 / 0x20.
    ToggleVerticalStabilizer,
    /// BAR4 overtorque limiter - oracle configuration bit Q.3 / 0x08.
    ToggleOvertorqueLimiter,
    /// BAR3 reverse pitch - the oracle control reverse toggles, applied to
    /// the semantic axes before conversion into oracle control bytes.
    ToggleInvertPitch,
    /// BAR3 reverse roll.
    ToggleInvertRoll,
    /// BAR3 reverse yaw (pedals).
    ToggleInvertYaw,
    /// BAR3 fantail/cyclic mixing - oracle configuration bit Q.0 / 0x01.
    ToggleFantailMix,
    /// BAR3 cyclic limit - oracle configuration bit Q.1 / 0x02 (the
    /// Right-Shift momentary override is unaffected, as in the oracle).
    ToggleCyclicLimit,
    /// BAR2 `|Y.4` See Blades from Inside row - the oracle detail bit
    /// `DAT_00412644 & 0x10`, persisted by this host under `[camera]`.
    ToggleSeeBladesFromInside,
    /// BAR2 sound-volume row - persisted oracle variable G/7. The boolean
    /// is the cyclic direction: true increments, false decrements.
    AdjustSoundVolume(bool),
    /// BAR2 in-game-music row - persisted oracle variable M/13.
    AdjustInGameMusic(bool),
    /// BAR2 menu-music row - persisted oracle variable GA/39.
    AdjustMenuMusic(bool),
    /// Host-only per-source trim row. These rows deliberately have no
    /// oracle preference bytes; they adjust the running mixer only.
    AdjustSfxCategory(SfxCategory, bool),
    /// VIDEO resolution row - the oracle's `|Z=n` variable write. Cycling
    /// commits live: the host rebuilds the framebuffer/cockpit art in place
    /// and persists the new geometry (`comanche.cfg` plus the retail-class
    /// `Z` mirror in `C3.SAV`).
    AdjustResolution(bool),
    /// BAR6 `|Y.0` Full Screen row - toggles the runtime video-variable
    /// bank's fullscreen bit; the shell applies the transition to the host
    /// window on the next presented frame.
    ToggleFullScreen,
    /// BAR6 `|L+6`/`|L-6` gamma row - cycles the runtime video-variable
    /// bank's gamma index 0..=6; the host applies it to the presented
    /// palette.
    AdjustGamma(bool),
    /// Host-only BAR6 renderer-backend row. CPU Original/CPU Enhanced/GPU
    /// selection is live presentation state and is persisted through
    /// `[enhancements]` by the host shell.
    CycleRenderer,
    /// Host-only BAR6 MSAA row. The hardware world renderer rebuilds at the
    /// newly selected sample count on the next presented frame and persists
    /// through `[enhancements]`.
    AdjustMsaa(bool),
    /// Host-only BAR6 FXAA row. The hardware world renderer rebuilds its
    /// post-processing path on the next presented frame and persists through
    /// `[enhancements]`.
    ToggleFxaa,
    /// Host-only terrain view/detail distance row. This cycles the same
    /// presentation-only level as Options → Video → Terrain Distance and is
    /// persisted through `[enhancements]` by the host shell.
    AdjustTerrainDistance(bool),
    /// Host-only object view/detail distance row, likewise presentation-only.
    AdjustObjectDistance(bool),
    /// BAR5 `SMIS` - serialize the live object table in the oracle `.POS`
    /// object-section form. Filesystem ownership belongs to the host.
    SaveMissionObjects,
    /// BAR5 `SWIN` - latch the mission win state. In the oracle this is an
    /// immediate win-flag write, not a scripted objective completion.
    SetWinFlag,
    /// BAR5 `EASY` - oracle editor flight-model preset. The handler ORs
    /// configuration bits 0x01/0x02/0x08/0x10/0x20; it is deliberately not
    /// the BAR4 Easy/Advanced variable-I toggle.
    EnableEasyFlightBits,
    /// BAR1 `ABOU` - the oracle's modal about-screen loop inside the menu.
    /// The overlay owns the modal directly; the command never reaches the
    /// host because the activation path swaps it for the about state.
    About,
    /// Host-only CHEATS category row - applies one oracle fixed-phrase
    /// cheat by its command tag (1..=7), exactly as if the phrase had been
    /// typed into the chat/cheat line. The oracle has no menu cheat rows;
    /// the payload is the oracle tag so the host runs the identical
    /// accepted-cheat path, including the score-invalidating counter.
    ApplyCheat(u8),
    /// Host-only toggleable cheat row - the stateful cheats (freeze time,
    /// invisibility, mercenary). Activation engages the effect exactly like
    /// the typed cheat (indefinitely for the countdown cheats, see the
    /// session) and a second activation cancels it. The cancel edge is
    /// host-only: the oracle cheats are one-way writes.
    ToggleCheat(u8),
}

impl PauseCommand {
    fn directional_adjustment(self) -> Option<bool> {
        match self {
            Self::AdjustSoundVolume(forward)
            | Self::AdjustInGameMusic(forward)
            | Self::AdjustMenuMusic(forward)
            | Self::AdjustSfxCategory(_, forward)
            | Self::AdjustResolution(forward)
            | Self::AdjustGamma(forward)
            | Self::AdjustMsaa(forward)
            | Self::AdjustTerrainDistance(forward)
            | Self::AdjustObjectDistance(forward) => Some(forward),
            _ => None,
        }
    }

    fn with_direction(self, forward: bool) -> Self {
        match self {
            Self::AdjustSoundVolume(_) => Self::AdjustSoundVolume(forward),
            Self::AdjustInGameMusic(_) => Self::AdjustInGameMusic(forward),
            Self::AdjustMenuMusic(_) => Self::AdjustMenuMusic(forward),
            Self::AdjustSfxCategory(category, _) => Self::AdjustSfxCategory(category, forward),
            Self::AdjustResolution(_) => Self::AdjustResolution(forward),
            Self::AdjustGamma(_) => Self::AdjustGamma(forward),
            Self::AdjustMsaa(_) => Self::AdjustMsaa(forward),
            Self::AdjustTerrainDistance(_) => Self::AdjustTerrainDistance(forward),
            Self::AdjustObjectDistance(_) => Self::AdjustObjectDistance(forward),
            other => other,
        }
    }

    /// The command emitted by Left/Right while a submenu row has focus.
    /// Cyclic rows carry their direction; two-state rows toggle regardless
    /// of direction. One-shot actions return `None` so horizontal input does
    /// not fire them accidentally.
    fn horizontal_adjustment(self, forward: bool) -> Option<Self> {
        if self.directional_adjustment().is_some() {
            return Some(self.with_direction(forward));
        }
        match self {
            Self::ToggleFlightModel
            | Self::ToggleHoverHold
            | Self::ToggleVerticalStabilizer
            | Self::ToggleOvertorqueLimiter
            | Self::ToggleInvertPitch
            | Self::ToggleInvertRoll
            | Self::ToggleInvertYaw
            | Self::ToggleFantailMix
            | Self::ToggleCyclicLimit
            | Self::ToggleSeeBladesFromInside
            | Self::ToggleFullScreen
            | Self::CycleRenderer
            | Self::ToggleFxaa
            | Self::ToggleCheat(_) => Some(self),
            _ => None,
        }
    }
}

/// Live snapshot of the tunables the OPTIONS/CONTROL submenus display,
/// filled by the host from the running session each frame - the menu
/// reflects the sim, never a stale copy.
#[derive(Debug, Clone, Copy)]
pub struct OptionsState {
    /// Oracle menu variable `I`: true when the Advanced flight model is
    /// selected.
    pub advanced_flight: bool,
    /// Oracle Q.4: centred-stick horizontal damping assist.
    pub hover_hold: bool,
    /// Oracle Q.5: collective-commands-target-altitude assist.
    pub vertical_stabilizer: bool,
    /// Oracle Q.3: collective overtorque cap assist.
    pub overtorque_limiter: bool,
    /// BAR3 control reverses - the semantic axis inversions.
    pub invert_pitch: bool,
    pub invert_roll: bool,
    pub invert_yaw: bool,
    /// Oracle Q.0: fantail/cyclic mixing assist.
    pub fantail_mix: bool,
    /// Oracle Q.1: cyclic-range limit assist.
    pub cyclic_limit: bool,
    /// Oracle detail bit `Y.4`: show the ownship/rotor blades in the
    /// cockpit rows whose mode-table aux6 byte permits it.
    pub see_blades_from_inside: bool,
    /// Persisted oracle eight-step audio rows G/M/GA.
    pub sound_volume: u8,
    pub in_game_music: u8,
    pub menu_music: u8,
    /// Configured next-launch framebuffer resolution shown by VIDEO.
    pub resolution_width: usize,
    pub resolution_height: usize,
    /// Oracle `Y.0`: the runtime video-variable bank's fullscreen bit.
    pub fullscreen: bool,
    /// Oracle `L`: the runtime video-variable bank's gamma index, 0..=6.
    pub gamma_index: u8,
    /// Host-only presentation backend selection shown by the Renderer row.
    /// This is not an oracle menu variable.
    pub renderer_mode: crate::config_store::RendererMode,
    /// Host-only MSAA mode shown by the MSAA row, plus the adapter-visible
    /// choices for the active presentation format. These are not oracle menu
    /// variables.
    pub gpu_msaa: crate::config_store::GpuMsaaMode,
    pub msaa_2x_supported: bool,
    pub msaa_4x_supported: bool,
    /// Host-only FXAA post-process selection shown by the FXAA row.
    pub gpu_fxaa: bool,
    /// Host-only terrain and object view/detail distance levels shown by
    /// VIDEO. These are presentation-only indexes into the shared
    /// render-distance scale table.
    pub terrain_distance_level: u8,
    pub object_distance_level: u8,
    /// True while the session has a staged multiplayer link - gates BAR1's
    /// DISC row exactly like the oracle's MP-link condition.
    pub multiplayer: bool,
    /// In-memory recording payload exists for BAR1 REVP.
    pub recording_available: bool,
    /// Playback state is active, making BAR1 TAKE meaningful.
    pub playback_active: bool,
    /// Host-only eight-step source-category trim indices.
    pub rotor_trim: u8,
    pub weapons_trim: u8,
    pub explosions_trim: u8,
    pub speech_trim: u8,
    pub effects_trim: u8,
    /// Host-only toggleable-cheat engagement state shown by the CHEATS
    /// rows: true while the effect is active (the pinned menu latch or -
    /// for the countdown cheats - a typed cheat's timer still running).
    pub cheat_freeze_active: bool,
    pub cheat_invisible_active: bool,
    pub cheat_mercenary_active: bool,
}

/// Runtime image of the two BAR6 video variables whose owned state is the
/// display path rather than the session: `Y.0` (fullscreen bit) and `L`
/// (gamma index 0..=6). The oracle's menu-variable bank at `DAT_0041262b`
/// is process-global and outlives any one session - mission rebuilds do not
/// reset it - so this host analogue lives as module-global atomics, not as
/// session fields. Written only through `PauseCommand` application.
static VIDEO_FULLSCREEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static VIDEO_GAMMA: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(GAMMA_INDEX_DEFAULT);

/// Oracle startup default for `L` (the variable bank loads 2). This is the
/// neutral level of the host's linear DAC-scale reconstruction.
const GAMMA_INDEX_DEFAULT: u8 = 2;
/// Inclusive range of the `|L+6` gamma row: cyclic 0..=6 like the oracle
/// variable-write cycle.
pub(crate) const GAMMA_INDEX_MAX: u8 = 6;

pub(crate) fn fullscreen_requested() -> bool {
    VIDEO_FULLSCREEN.load(std::sync::atomic::Ordering::Relaxed)
}

fn toggle_fullscreen_requested() {
    VIDEO_FULLSCREEN.fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn gamma_index() -> u8 {
    VIDEO_GAMMA.load(std::sync::atomic::Ordering::Relaxed)
}

/// Cyclic `|L+6`/`|L-6` update: forward increments 0->6->0, backward
/// decrements 0->6->0 - the oracle variable-write cycle wraps at `n`.
fn cycle_gamma_index(forward: bool) {
    let next = match (gamma_index(), forward) {
        (GAMMA_INDEX_MAX, true) => 0,
        (0, false) => GAMMA_INDEX_MAX,
        (index, true) => index + 1,
        (index, false) => index - 1,
    };
    VIDEO_GAMMA.store(next, std::sync::atomic::Ordering::Relaxed);
}

/// The video-variable bank's effect for `ToggleFullScreen`/`AdjustGamma`:
/// the command's owned state is the bank itself, applied here so both the
/// menu display and the host read one value.
pub(crate) fn apply_video_variable(command: PauseCommand) {
    match command {
        PauseCommand::ToggleFullScreen => toggle_fullscreen_requested(),
        PauseCommand::AdjustGamma(forward) => cycle_gamma_index(forward),
        _ => {}
    }
}

/// One submenu item: label text plus the oracle action token.
struct BarItem {
    label: &'static str,
    token: &'static str,
    command: PauseCommand,
    /// Conditional-text gate - the oracle MNU `<`-suffixed visibility
    /// conditions, evaluated against the live options snapshot so the menu
    /// hides rows the sim state makes meaningless.
    visible: fn(&OptionsState) -> bool,
    /// Host UI enablement gate. Disabled rows remain visible in the dim ramp
    /// but do not activate; unlike oracle visibility conditions they leave
    /// the row in place so unsupported presentation state stays legible.
    enabled: fn(&OptionsState) -> bool,
}

const fn item(label: &'static str, token: &'static str, command: PauseCommand) -> BarItem {
    BarItem {
        label,
        token,
        command,
        visible: always_visible,
        enabled: always_enabled,
    }
}

fn always_visible(_: &OptionsState) -> bool {
    true
}

fn always_enabled(_: &OptionsState) -> bool {
    true
}

/// Hardware anti-aliasing controls exist only while the GPU presentation
/// backend is active. They stay visible but disabled on the CPU backend.
fn gpu_renderer_only(options: &OptionsState) -> bool {
    options.renderer_mode == crate::config_store::RendererMode::Gpu
}

/// MSAA is useful only when the active adapter exposes at least one
/// nonzero sample count for the presentation format.
fn gpu_msaa_available(options: &OptionsState) -> bool {
    gpu_renderer_only(options) && (options.msaa_2x_supported || options.msaa_4x_supported)
}

/// BAR4's `|I=0<` gate: the overtorque row appears only under the Advanced
/// flight model.
fn advanced_flight_only(options: &OptionsState) -> bool {
    options.advanced_flight
}

/// BAR1's DISC gate: the disconnect row appears only while the session is
/// networked - the oracle conditions the row on a live MP link object.
fn multiplayer_only(options: &OptionsState) -> bool {
    options.multiplayer
}

/// BAR1's RMIS gate: the oracle hides Restart Mission once the active
/// player count reaches two (DAT_0040eb48 >= 2) - a lobby mission cannot
/// be rebuilt independently of the server-owned epoch.
fn single_player_only(options: &OptionsState) -> bool {
    !options.multiplayer
}

/// REVP needs a single-player in-memory recording payload.
fn mission_playback_available(options: &OptionsState) -> bool {
    single_player_only(options) && options.recording_available
}

/// TAKE exists only while playback is the active input owner.
fn takeover_available(options: &OptionsState) -> bool {
    single_player_only(options) && options.playback_active
}

/// One BAR0 category: the bar cell label and its vertical submenu items in
/// oracle order.
struct Category {
    label: &'static str,
    items: &'static [BarItem],
}

/// BAR1 functional subset in oracle order, then the BAR4 flight-option
/// subset. DISC is visible only while a multiplayer session is staged;
/// playback rows follow the recording state machine's conditional visibility.
const GAME_ITEMS: &[BarItem] = &[
    item("Exit Menu", "_ESC", PauseCommand::Resume),
    BarItem {
        label: "Restart Mission",
        token: "RMIS",
        command: PauseCommand::Restart,
        visible: single_player_only,
        enabled: always_enabled,
    },
    BarItem {
        label: "Mission Playback",
        token: "REVP",
        command: PauseCommand::MissionPlayback,
        visible: mission_playback_available,
        enabled: always_enabled,
    },
    BarItem {
        label: "Takeover Playback",
        token: "TAKE",
        command: PauseCommand::TakeoverPlayback,
        visible: takeover_available,
        enabled: always_enabled,
    },
    item("About Comanche Gold", "ABOU", PauseCommand::About),
    item("End Mission", "ABRT", PauseCommand::EndMission),
    BarItem {
        label: "Disconnect",
        token: "DISC",
        command: PauseCommand::Disconnect,
        visible: multiplayer_only,
        enabled: always_enabled,
    },
    item("Exit Game", "EXIT", PauseCommand::ExitGame),
];

const OPTIONS_ITEMS: &[BarItem] = &[
    // This row is variable I (`|I=0` / `|I=1`) in BAR4, not the hidden
    // one-shot EASY dispatcher token. FLGT is an internal dispatch handle.
    item("Flight Model", "FLGT", PauseCommand::ToggleFlightModel),
    item("Hover Hold (J)", "HOVH", PauseCommand::ToggleHoverHold),
    item(
        "Vertical Stabilizer",
        "VSTB",
        PauseCommand::ToggleVerticalStabilizer,
    ),
    // `|I=0<`: the oracle hides the overtorque row under the Easy flight
    // model.
    BarItem {
        label: "Limit Collective to avoid Overtorque",
        token: "OVTQ",
        command: PauseCommand::ToggleOvertorqueLimiter,
        visible: advanced_flight_only,
        enabled: always_enabled,
    },
];

/// BAR3 control subset: the reverses, mixing, and cyclic-limit rows have
/// live engine support. Joystick select/calibration, throttle/pedal
/// enables, and hat-switch mode are host-hardware rows that land with the
/// device layer.
const CONTROL_ITEMS: &[BarItem] = &[
    item("Reverse Pitch", "RVSP", PauseCommand::ToggleInvertPitch),
    item("Reverse Roll", "RVSR", PauseCommand::ToggleInvertRoll),
    item("Reverse Yaw", "RVSY", PauseCommand::ToggleInvertYaw),
    item(
        "Fantail mixed with Cyclic",
        "MIXC",
        PauseCommand::ToggleFantailMix,
    ),
    item(
        "Limit Cyclic Range (SHIFT toggles)",
        "CYCL",
        PauseCommand::ToggleCyclicLimit,
    ),
];

/// BAR2 detail/audio subset. The blade row is the retail script's direct
/// `|Y.4` variable write (not a dispatcher token); using that spelling here
/// keeps the row provenance attached to the internal dispatch handle. The
/// G/M/GA rows are the oracle's persisted volume variables. The remaining
/// rows are host-only source-category trims layered under G; they are
/// explicitly runtime mixer controls rather than invented `C3.SAV` bytes.
const DETAIL_ITEMS: &[BarItem] = &[
    item(
        "See Blades from Inside",
        "Y.4",
        PauseCommand::ToggleSeeBladesFromInside,
    ),
    item(
        "Sound Volume (+/-)",
        "SNDV",
        PauseCommand::AdjustSoundVolume(true),
    ),
    item(
        "Menu Music (+/-)",
        "MMUV",
        PauseCommand::AdjustMenuMusic(true),
    ),
    item(
        "In-Game Music (+/-)",
        "MUSV",
        PauseCommand::AdjustInGameMusic(true),
    ),
    item(
        "Rotor Trim",
        "ROTV",
        PauseCommand::AdjustSfxCategory(SfxCategory::Rotor, true),
    ),
    item(
        "Weapons Trim",
        "WPNV",
        PauseCommand::AdjustSfxCategory(SfxCategory::Weapons, true),
    ),
    item(
        "Explosion Trim",
        "EXPV",
        PauseCommand::AdjustSfxCategory(SfxCategory::Explosions, true),
    ),
    item(
        "Speech Trim",
        "SPCH",
        PauseCommand::AdjustSfxCategory(SfxCategory::Speech, true),
    ),
    item(
        "Effects Trim",
        "EFXV",
        PauseCommand::AdjustSfxCategory(SfxCategory::Effects, true),
    ),
];

/// BAR6's functional rows in oracle order, followed by the host-only
/// renderer-backend row. Full Screen (`|Y.0`) and Gamma (`|L+6`) write the
/// runtime video-variable bank, which the shell applies to the host window
/// and presented palette. The `640x480 Menus` row (`|Y.1`) is a
/// frontend-screen variable with no in-mission meaning and stays
/// unimplemented. The resolution row is the oracle's `|Z=n` write: the host
/// rebuilds the live framebuffer/cockpit allocations at the new geometry
/// immediately and persists it.
const VIDEO_ITEMS: &[BarItem] = &[
    item("Full Screen", "FSCR", PauseCommand::ToggleFullScreen),
    item("Gamma (+/-)", "GAMA", PauseCommand::AdjustGamma(true)),
    item("Resolution", "VRES", PauseCommand::AdjustResolution(true)),
    item("Renderer", "REND", PauseCommand::CycleRenderer),
    BarItem {
        label: "MSAA",
        token: "MSAA",
        command: PauseCommand::AdjustMsaa(true),
        visible: always_visible,
        enabled: gpu_msaa_available,
    },
    BarItem {
        label: "FXAA",
        token: "FXAA",
        command: PauseCommand::ToggleFxaa,
        visible: always_visible,
        enabled: gpu_renderer_only,
    },
    item(
        "Terrain Distance",
        "TDST",
        PauseCommand::AdjustTerrainDistance(true),
    ),
    item(
        "Object Detail/Dist",
        "ODST",
        PauseCommand::AdjustObjectDistance(true),
    ),
];

/// Host-only CHEATS category: quick-use rows for the oracle's typed
/// fixed-phrase cheats. The oracle exposes these only through the chat/cheat
/// line matcher 004c1fa1 - there are no menu rows - so the tokens here are
/// invented host dispatch handles, not oracle MNU tokens. Labels are the
/// plain-words effect; the state column shows the typed phrase so the rows
/// double as a reference. The byte payload is the oracle command tag; the
/// host runs the identical accepted-cheat path (counter increment, feedback
/// message, tag effect). Wingman-kill phrases are deliberately absent: they
/// are command posts rather than score-invalidating cheats, and the M
/// team-mate orders modal already covers wingman control.
const CHEAT_ITEMS: &[BarItem] = &[
    item("Repair Damage", "FIXM", PauseCommand::ApplyCheat(1)),
    item("Rearm", "REAR", PauseCommand::ApplyCheat(2)),
    item("Max Ammo", "OVRK", PauseCommand::ApplyCheat(3)),
    // Freeze Time / Invisible / Mercenary are the stateful rows: they
    // toggle. The oracle countdown cheats decay to expiry after 0xe10
    // object-phase ticks (~60 s); this engine deliberately removes that
    // decay in cg-core, so any activation - menu or typed - is a binary
    // per-mission state and the row is its off switch.
    item("Freeze Time", "FRZT", PauseCommand::ToggleCheat(4)),
    item("Invisible", "INVS", PauseCommand::ToggleCheat(5)),
    item("GPS Hellfires", "GPSH", PauseCommand::ApplyCheat(6)),
    item("Mercenary", "MERC", PauseCommand::ToggleCheat(7)),
];

/// Functional BAR5 subset in oracle order. Recording controls require the
/// host playback state machine and ECLR requires the oracle's broader object
/// reinitialization cascade; those rows are absent rather than dead-buttoned.
/// SMIS and SWIN are unconditional dispatch rows in 004b72c2 once the hidden
/// category itself is visible.
const EDIT_ITEMS: &[BarItem] = &[
    item("Save .POS File", "SMIS", PauseCommand::SaveMissionObjects),
    item("Set Win Flag", "SWIN", PauseCommand::SetWinFlag),
    item(
        "Easy Flight Model",
        "EASY",
        PauseCommand::EnableEasyFlightBits,
    ),
];

const CATEGORIES: &[Category] = &[
    // BAR0 spellings include the retail script's padding spaces and title
    // case. Those spaces are part of FONTMGR's measured widths.
    Category {
        label: " Game ",
        items: GAME_ITEMS,
    },
    Category {
        label: " Control ",
        items: CONTROL_ITEMS,
    },
    Category {
        label: " Options ",
        items: OPTIONS_ITEMS,
    },
    Category {
        label: " Detail ",
        items: DETAIL_ITEMS,
    },
    Category {
        label: " Video ",
        items: VIDEO_ITEMS,
    },
    // Host-only category - no oracle BAR0 cell. It sits ahead of EDIT so
    // the retail-hidden suffix gate keeps EDIT last and Cheats visible in
    // the default X=0 configuration.
    Category {
        label: " Cheats ",
        items: CHEAT_ITEMS,
    },
    Category {
        label: " Edit ",
        items: EDIT_ITEMS,
    },
];

/// Number of categories exposed when FONTMGR variable X bit 0 is clear. The
/// EDIT cell is the final BAR0 cell in the retail MNU, so visibility is a
/// simple suffix gate rather than a reordering of the oracle row.
const CATEGORIES_WITHOUT_EDIT: usize = CATEGORIES.len() - 1;

/// Which BAR0 level owns the keyboard cursor. The oracle has only the
/// always-live column/row pair; the host splits horizontal navigation so
/// tabs and submenu values do not compete for the same keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuFocus {
    /// The horizontal category bar. Left/right switch categories.
    Category,
    /// The selected category's dropped submenu. Left/right adjust values.
    Item,
}

/// The in-mission escape-overlay state (`PauseOverlay` is the retained code
/// name; the overlay itself does not freeze the sim). The active category is
/// the bar selection; keyboard focus chooses between that bar and the
/// dropped submenu. Layout recomputes per frame from the live framebuffer
/// size, matching the oracle's per-frame `menu_frame_draw` behavior.
pub struct PauseOverlay {
    /// Active category index into CATEGORIES - oracle `DAT_00458896`.
    category: usize,
    /// Highlighted row inside the dropped submenu - oracle `DAT_00458897`.
    /// The row selection is retained while category focus owns the cursor so
    /// returning downward restores the same option; `None` is only the
    /// degenerate all-rows-gated submenu.
    item: Option<usize>,
    /// Host keyboard-focus level: the tab bar or the dropped submenu.
    focus: MenuFocus,
    /// FONTMGR dispatch structure: activation returns the token's
    /// big-endian dword and the dispatcher compares it against this
    /// handler table.
    dispatch: fontmgr::DispatchTable<PauseCommand>,
    /// Runtime state of FONTMGR variable X bit 0. Retail startup clears the
    /// bit while loading `C3.SAV`; when clear, the final EDIT bar cell and its
    /// BAR5 submenu are absent exactly as the MNU `|X:0<` line prescribes.
    edit_enabled: bool,
    /// Oracle `DAT_00413d5c`: the activation path sets the flag and the next
    /// item-highlight draw consumes it, inverting the highlight for one
    /// presented frame - the visual half of the activation feedback whose
    /// other half is the `0xd280` blip sample.
    activation_flash: bool,
    /// Hit rectangles for the bar cells, in category order, captured at draw
    /// time - the oracle's 10-dword control records are likewise built when
    /// the menu lays out, and `FUN_00458911` dispatches click event `0x210`
    /// against them. Empty until the first draw.
    cell_hit_rects: Vec<input::HitRect>,
    /// Hit rectangles for the dropped submenu's visible rows, in row order.
    row_hit_rects: Vec<input::HitRect>,
    /// BAR1 `ABOU` modal: true while the about screen owns the overlay -
    /// the oracle runs the about loop inside the menu frame until a key
    /// press or click returns control to the dropped submenu.
    about: bool,
}

impl Default for PauseOverlay {
    fn default() -> Self {
        Self::new(false)
    }
}

impl PauseOverlay {
    pub fn new(edit_enabled: bool) -> Self {
        let mut dispatch = fontmgr::DispatchTable::default();
        for category in CATEGORIES {
            for item in category.items {
                dispatch.install(item.token, item.command);
            }
        }
        Self {
            category: 0,
            item: Some(0),
            focus: MenuFocus::Category,
            dispatch,
            edit_enabled,
            activation_flash: false,
            cell_hit_rects: Vec::new(),
            row_hit_rects: Vec::new(),
            about: false,
        }
    }

    fn categories(&self) -> &'static [Category] {
        if self.edit_enabled {
            CATEGORIES
        } else {
            &CATEGORIES[..CATEGORIES_WITHOUT_EDIT]
        }
    }

    /// Submenu rows visible under the current options snapshot - the oracle's
    /// conditional-text gates (`|I=0<`) are part of the row model, so
    /// navigation and drawing iterate the same filtered list. The item table
    /// is static, so the row references do not borrow the overlay.
    fn visible_items(&self, options: &OptionsState) -> Vec<&'static BarItem> {
        self.categories()[self.category]
            .items
            .iter()
            .filter(|item| (item.visible)(options))
            .collect()
    }

    /// The oracle activation epilogue: every token dispatch or `+`/`-`
    /// adjustment arms the one-frame inverted-highlight flash
    /// (`DAT_00413d5c`) and sounds the `0xd280` blip. `ABOU` is consumed
    /// here - the oracle about modal runs inside the menu frame, so the
    /// overlay latches its about state instead of reporting a host command.
    fn activate(&mut self, command: PauseCommand) -> PauseCommand {
        self.activation_flash = true;
        if command == PauseCommand::About {
            self.about = true;
            return PauseCommand::None;
        }
        command
    }

    /// Advance the overlay by one input quantum against the live options
    /// snapshot (conditional-text gates shrink the row list the selection
    /// indexes). The host splits the oracle's always-live column/row state
    /// into two keyboard levels: category focus makes left/right step the
    /// bar and reset the remembered row to 0, while item focus makes
    /// left/right adjust the highlighted row's value. Down or Enter enters
    /// item focus at the remembered row; Up enters its last row, and Up
    /// from the first row returns to the bar. Accept dispatches the
    /// highlighted row token, directional rows also consume
    /// the oracle's `-`/`+` cyclic-write keys, and Escape dispatches `_ESC`
    /// unconditionally, closing the whole menu. A primary click (oracle
    /// event `0x210`) hit-tests the control records captured at draw time
    /// and follows the same activation path - bar cells select the dropped
    /// submenu, rows dispatch their token.
    pub fn update(
        &mut self,
        input: &InputState,
        keybinds: &Keybinds,
        options: &OptionsState,
        mouse: &cg_shell::MouseState,
    ) -> PauseCommand {
        self.update_with_pad(input, keybinds, options, mouse, None)
    }

    /// `update` plus the mission pad's raw menu edges. The shared key-event
    /// stream cannot express BAR0's horizontal split - the shoulder buttons
    /// and the D-pad's left/right pair both step tabs while the tab bar owns
    /// the cursor, but only the D-pad adjusts the highlighted row's value
    /// once item focus owns it - so the host passes the quantized edges
    /// through separately. Keyboard callers use `update`, which supplies no
    /// pad edges.
    pub fn update_with_pad(
        &mut self,
        input: &InputState,
        keybinds: &Keybinds,
        options: &OptionsState,
        mouse: &cg_shell::MouseState,
        pad: Option<input::MenuPadEdges>,
    ) -> PauseCommand {
        // `ABOU` modal: the oracle about loop owns the frame until any key
        // press or mouse click returns to the dropped submenu - no
        // navigation, no dispatch.
        if self.about {
            if !input.events.is_empty()
                || mouse.pressed_edge(cg_shell::mouse_button::LEFT)
                || mouse.pressed_edge(cg_shell::mouse_button::RIGHT)
            {
                self.about = false;
            }
            return PauseCommand::None;
        }
        let left = input::action_edge(input, keybinds, MENU_LEFT);
        let right = input::action_edge(input, keybinds, MENU_RIGHT);
        let up = input::action_edge(input, keybinds, MENU_UP);
        let down = input::action_edge(input, keybinds, MENU_DOWN);
        let accept = input::action_edge(input, keybinds, MENU_ACCEPT);
        let back = input::action_edge(input, keybinds, MENU_BACK)
            || input::action_edge(input, keybinds, MISSION_EXIT);
        // Pad horizontal split: `tab_*` edges come from the shoulder-button
        // bindings and `left`/`right` from the D-pad value bindings.
        let pad_tab_left = pad.map(|edges| edges.tab_left).unwrap_or(false);
        let pad_tab_right = pad.map(|edges| edges.tab_right).unwrap_or(false);
        let pad_value_left = pad.map(|edges| edges.left).unwrap_or(false);
        let pad_value_right = pad.map(|edges| edges.right).unwrap_or(false);
        let category_count = self.categories().len();

        // Oracle `0x210` click dispatch: the hit test runs against the
        // control records built at draw, before key handling, and the hit
        // item activates exactly as if Enter had been pressed on it.
        if mouse.pressed_edge(cg_shell::mouse_button::LEFT) {
            let items = self.visible_items(options);
            if self.item.is_some() {
                for (row, rect) in self.row_hit_rects.iter().enumerate() {
                    if rect.click_edge(mouse, cg_shell::mouse_button::LEFT)
                        && row < items.len()
                    {
                        self.item = Some(row);
                        self.focus = MenuFocus::Item;
                        if !(items[row].enabled)(options) {
                            return PauseCommand::None;
                        }
                        return self.activate(items[row].command);
                    }
                }
            }
            for (cell, rect) in self.cell_hit_rects.iter().enumerate() {
                if rect.click_edge(mouse, cg_shell::mouse_button::LEFT)
                    && cell < category_count
                {
                    self.category = cell;
                    self.item = Some(0);
                    self.focus = MenuFocus::Item;
                    self.activation_flash = true;
                    return PauseCommand::None;
                }
            }
        }

        // `FUN_00458911` returns the `_ESC` token from either state the
        // moment the Escape event arrives; the dispatcher tears the whole
        // menu down. There is no collapse-the-submenu-first step.
        if back {
            self.item = None;
            return PauseCommand::Resume;
        }

        let items = self.visible_items(options);
        if items.is_empty() {
            // The only state with nothing dropped: every row is hidden by a
            // conditional-text gate.
            self.item = None;
            self.focus = MenuFocus::Category;
            return PauseCommand::None;
        }
        // A visibility gate may have shrunk the row list since the selection
        // was made; keep the remembered row clamped while category focus
        // owns the cursor.
        let row = self.item.unwrap_or(0).min(items.len() - 1);
        self.item = Some(row);

        if self.focus == MenuFocus::Category {
            if pad_tab_left || pad_tab_right {
                // Shoulder buttons own tab steps on the bar and keep bar
                // focus, mirroring the keyboard column-step reset.
                self.category = if pad_tab_left {
                    (self.category + category_count - 1) % category_count
                } else {
                    (self.category + 1) % category_count
                };
                self.item = Some(0);
                return PauseCommand::None;
            }
            if left || right || pad_value_left || pad_value_right {
                // Bar focus owns horizontal navigation for both the keyboard
                // arrows and the pad's D-pad pair, stepping the category and
                // resetting the row index exactly like the oracle's
                // column-step branches. The D-pad joins option values only
                // once item focus owns the cursor.
                self.category = if left || pad_value_left {
                    (self.category + category_count - 1) % category_count
                } else {
                    (self.category + 1) % category_count
                };
                self.item = Some(0);
                return PauseCommand::None;
            }
            if up {
                // Up on the tab bar is the wrap-around entry into the
                // submenu's last row; Down/Enter keep the remembered row.
                self.focus = MenuFocus::Item;
                self.item = Some(items.len() - 1);
                return PauseCommand::None;
            }
            if down || accept {
                self.focus = MenuFocus::Item;
                return PauseCommand::None;
            }
            return PauseCommand::None;
        } else if pad_tab_left || pad_tab_right {
            // In item focus the shoulder buttons still step tabs but keep
            // submenu focus so the next D-pad horizontal press adjusts the
            // new category's row 0.
            self.category = if pad_tab_left {
                (self.category + category_count - 1) % category_count
            } else {
                (self.category + 1) % category_count
            };
            self.item = Some(0);
            return PauseCommand::None;
        }

        if up {
            if row == 0 {
                // The first submenu row's upward edge is the host's return
                // path to the tab bar; lower rows move within the submenu.
                self.focus = MenuFocus::Category;
                return PauseCommand::None;
            }
            self.item = Some(row - 1);
        }
        if down {
            self.item = Some((row + 1) % items.len());
        }
        let row = self.item.unwrap_or(row).min(items.len() - 1);
        self.item = Some(row);
        let row_item = items[row];
        let row_enabled = (row_item.enabled)(options);
        let row_command = row_item.command;

        // Item focus gives horizontal input to the selected option. Cyclic
        // rows take left/right as decrement/increment; two-state rows toggle;
        // one-shot actions remain Enter-only so arrows cannot fire them. The
        // pad's D-pad left/right edges join the keyboard arrows here.
        let adjust_left = left || pad_value_left;
        let adjust_right = right || pad_value_right;
        if row_enabled && (adjust_left || adjust_right) {
            if let Some(command) = row_command.horizontal_adjustment(!adjust_left) {
                return self.activate(command);
            }
        }
        // Directional rows also consume the oracle input core's two
        // activation directions for cyclic `|X+n` writes: the physical '-'
        // keys (Minus and NumpadSubtract - oracle 0x0c and 'J') decrement,
        // '+' keys (NumpadAdd/Equal) increment. Both are rebindable actions.
        let decrement = input::action_event_count(input, keybinds, MENU_DECREMENT) > 0;
        let increment = input::action_event_count(input, keybinds, MENU_INCREMENT) > 0;
        if row_enabled && decrement && row_command.directional_adjustment().is_some() {
            return self.activate(row_command.with_direction(false));
        }
        if row_enabled && increment && row_command.directional_adjustment().is_some() {
            return self.activate(row_command.with_direction(true));
        }
        if row_enabled && accept {
            // Activation applies the highlighted submenu row's token - the
            // oracle evaluates `DAT_004138d8`/`DAT_004138d4` for the item at
            // `DAT_00458897`, not for the column cell itself.
            let token = items[row].token;
            if let Some(command) = self.dispatch.lookup(token) {
                return self.activate(*command);
            }
        }
        PauseCommand::None
    }

    /// Draw the boxed category bar with the selected cell's submenu dropped
    /// beneath it, over the already-rendered mission frame - the oracle's
    /// in-mission chrome is the boxed style, not the translucent shadow
    /// style. `light`/`dark`/`shadow`/`dim` are palette indices resolved by
    /// the host against the mission palette. Takes `&mut self` because the
    /// first highlighted draw consumes the `DAT_00413d5c` activation-flash
    /// latch, exactly as the oracle's highlight-fill routine decrements it.
    pub fn draw(
        &mut self,
        out: &mut [u8],
        width: i32,
        height: i32,
        light: u8,
        dark: u8,
        _shadow: u8,
        dim: u8,
        text_scale: i32,
        options: &OptionsState,
        font: Option<&cg_asset::FntFont>,
        text_ramps: &[[u8; 24]; 4],
        darken: &[u8; 256],
    ) {
        // `ABOU` modal: the oracle's about loop replaces the menu drawing
        // with its own screen until dismissed. Ours presents the same
        // modal idiom - a centered framed panel over the live frame.
        if self.about {
            let edges = frontend_visuals::FrameEdges {
                light,
                corner: light,
                dark,
            };
            let panel_w = (width * 2 / 3).max(120);
            let panel_h = 6 * 8 * text_scale;
            let px = (width - panel_w).max(0) / 2;
            let py = (height - panel_h).max(0) / 2;
            frontend_visuals::draw_boxed_frame(
                out,
                width.max(0) as usize,
                height.max(0) as usize,
                Rect::new(px, py, panel_w, panel_h),
                edges,
                darken,
            );
            for (row, line) in [
                "COMANCHE GOLD",
                "Clean-room reimplementation",
                "",
                "Press any key",
            ]
            .iter()
            .enumerate()
            {
                crate::draw2d::draw_centered(
                    out,
                    width,
                    height,
                    line,
                    py + (2 + row as i32) * 8 * text_scale,
                    text_scale,
                    if row == 0 { light } else { dim },
                );
            }
            return;
        }
        let cell_height = font
            .map(|font| i32::from(font.cell_height))
            .unwrap_or(8 * text_scale);
        // Oracle horizontal frame height is maximum cell height + 6. Items
        // themselves occupy the inset rows y=2..cell+4.
        let bar_height = cell_height + 6;
        let row_height = font
            .map(|font| font.line_advance())
            .unwrap_or(cell_height + 1);
        let edges = frontend_visuals::FrameEdges {
            light,
            corner: light,
            dark,
        };
        let categories = self.categories();
        let measured_widths: Vec<i32> = categories
            .iter()
            .map(|category| {
                font.map(|font| fnt_text_width(font, category.label))
                    .unwrap_or(category.label.chars().count() as i32 * 4 * text_scale)
            })
            .collect();
        let horizontal_spacing = font
            .map(|font| i32::from(font.horizontal_spacing))
            .unwrap_or(0);
        let rects = fontmgr::layout_horizontal(&measured_widths, horizontal_spacing, cell_height);
        // Refresh the oracle-style control records clicks dispatch against.
        self.cell_hit_rects = rects
            .iter()
            .map(|rect| input::HitRect::new(rect.x0, rect.y0, rect.x1, rect.y1))
            .collect();
        // The in-mission bar uses the oracle's boxed frame style: bevel
        // edges, a translucent darkened interior, and the black drop line
        // beneath - the reference frame shows the top light edge and the
        // shadow row under the bar.
        frontend_visuals::draw_boxed_frame(
            out,
            width.max(0) as usize,
            height.max(0) as usize,
            Rect::new(0, 0, width, bar_height),
            edges,
            darken,
        );
        // The oracle's flash latch is consumed by the first highlighted draw
        // after activation: the bar cell in tab focus, otherwise the row.
        let mut flash = std::mem::take(&mut self.activation_flash);
        for (i, category) in categories.iter().enumerate() {
            let rect = rects[i];
            // The horizontal renderer is a continuous left-to-right text
            // stream. Every item's text origin is highlight.x+2; it is not
            // centered within its hit cell.
            let tx = rect.x0 + 2;
            // Only tab focus paints the category cell. Item focus leaves
            // the bar unhighlighted so the dropped row is the sole cursor.
            let cell_selected = self.focus == MenuFocus::Category && i == self.category;
            if cell_selected {
                // Selected cell: the boxed-style solid light fill - dark
                // text on the light box, exactly as the reference shows.
                frontend_visuals::draw_item_highlight_fill(
                    out,
                    width.max(0) as usize,
                    height.max(0) as usize,
                    Rect::new(rect.x0, rect.y0, rect.x1 - rect.x0, rect.y1 - rect.y0),
                    edges,
                    flash,
                );
                flash = false;
            }
            if let Some(font) = font {
                // menu_frame_draw puts the text clipping top at frame.y+3;
                // the line renderer then adds the font baseline offset.
                let baseline = 3 + i32::from(font.baseline_offset);
                // Highlighted cells render dark-on-light; cell 0 carries the
                // MNU `|w` white ramp, the rest `|g` green.
                let ramp = &text_ramps[if cell_selected {
                    3
                } else if i == 0 {
                    0
                } else {
                    1
                }];
                draw_fnt_text_raw(out, width, height, font, tx, baseline, category.label, ramp);
            } else {
                let ty = rect.y0 + 1;
                let pen = if cell_selected { dark } else { light };
                crate::draw2d::draw_text(
                    out,
                    width,
                    height,
                    category.label,
                    tx,
                    ty,
                    text_scale,
                    pen,
                );
            }
        }
        if self.item.is_some() {
            // The dropped panel stays visible while the tab bar owns focus;
            // only item focus paints the row highlight.
            let selected_row = if self.focus == MenuFocus::Item {
                self.item
            } else {
                None
            };
            // Draw the same conditionally-visible row list `update`
            // navigates; oracle `<`-gated rows leave no gap.
            let items = self.visible_items(options);
            let anchor = rects[self.category];
            // Vertical submenu panel dropped from the active category cell.
            // Width covers the longest label plus its state column; rows
            // are the oracle vertical layout's fixed-height items.
            let panel_width = if let Some(font) = font {
                items
                    .iter()
                    .map(|item| {
                        fnt_text_width(font, item.label)
                            + option_state_text(item.command, options)
                                .map(|(state, _)| fnt_text_width(font, &state) + 12)
                                .unwrap_or(0)
                            + 10
                    })
                    .max()
                    .unwrap_or(anchor.x1 - anchor.x0)
            } else {
                items
                    .iter()
                    .map(|item| item.label.chars().count() + 11)
                    .max()
                    .unwrap_or(0) as i32
                    * 4
                    * text_scale
            }
            .max(anchor.x1 - anchor.x0);
            // Oracle vertical-frame origin (`FUN_00458c7a`): x is the cell's
            // left edge minus 2, y is cell.y + cell.h + 3 - the dropped panel
            // hangs a couple of pixels left of and below the cell frame.
            let px0 = (anchor.x0 - 2).clamp(0, (width - panel_width).max(0));
            let py0 = bar_height + 3;
            let panel_height = items.len() as i32 * row_height + 4 * text_scale;
            let rect = fontmgr::ItemRect {
                x0: px0,
                y0: py0,
                x1: (px0 + panel_width).min(width),
                y1: (py0 + panel_height).min(height),
            };
            frontend_visuals::draw_boxed_frame(
                out,
                width.max(0) as usize,
                height.max(0) as usize,
                Rect::new(rect.x0, rect.y0, rect.x1 - rect.x0, rect.y1 - rect.y0),
                edges,
                darken,
            );
            self.row_hit_rects.clear();
            for (row, item) in items.iter().enumerate() {
                let line_top = py0 + 2 * text_scale + row as i32 * row_height;
                let row_rect = Rect::new(
                    px0,
                    line_top - 1,
                    rect.x1 - px0,
                    font.map(|font| i32::from(font.cell_height) + 2)
                        .unwrap_or(8 * text_scale),
                );
                // Same rectangle in oracle inclusive-end form, kept for the
                // `0x210` click hit test.
                self.row_hit_rects.push(input::HitRect::new(
                    row_rect.x,
                    row_rect.y,
                    row_rect.x + row_rect.w - 1,
                    row_rect.y + row_rect.h - 1,
                ));
                if Some(row) == selected_row {
                    // Boxed-style solid light fill; the row text keeps its
                    // green/red ramp over the light box. Item-focus
                    // activations flash here because no bar cell is
                    // highlighted to consume the latch.
                    frontend_visuals::draw_item_highlight_fill(
                        out,
                        width.max(0) as usize,
                        height.max(0) as usize,
                        row_rect,
                        edges,
                        std::mem::take(&mut flash),
                    );
                }
                let item_enabled = (item.enabled)(options);
                if let Some(font) = font {
                    let baseline = line_top + i32::from(font.baseline_offset);
                    let item_ramp = &text_ramps[if !item_enabled {
                        3
                    } else {
                        match item.command {
                            PauseCommand::EndMission | PauseCommand::ExitGame => 2,
                            _ => 1,
                        }
                    }];
                    draw_fnt_text_raw(
                        out,
                        width,
                        height,
                        font,
                        px0 + 4,
                        baseline,
                        item.label,
                        item_ramp,
                    );
                    if let Some((state, on)) = option_state_text(item.command, options) {
                        let state_ramp = &text_ramps[if item_enabled && on { 0 } else { 3 }];
                        let sx = rect.x1 - fnt_text_width(font, &state) - 4;
                        draw_fnt_text_raw(
                            out, width, height, font, sx, baseline, &state, state_ramp,
                        );
                    }
                } else {
                    crate::draw2d::draw_text(
                        out,
                        width,
                        height,
                        item.label,
                        px0 + 2 * text_scale,
                        line_top,
                        text_scale,
                        if item_enabled { light } else { dim },
                    );
                    if let Some((state, on)) = option_state_text(item.command, options) {
                        let color = if item_enabled && on { light } else { dim };
                        let sx = rect.x1 - (state.chars().count() as i32 + 1) * 4 * text_scale;
                        crate::draw2d::draw_text(
                            out, width, height, &state, sx, line_top, text_scale, color,
                        );
                    }
                }
            }
        }
    }

    /// Total submenu item count across categories, exposed for tests.
    #[cfg(test)]
    pub fn item_count(&self) -> usize {
        self.categories().iter().map(|c| c.items.len()).sum()
    }
}

/// Oracle line measurement: advances include inter-character spacing, then
/// the measure epilogue subtracts the final font's trailing spacing once.
fn fnt_text_width(font: &cg_asset::FntFont, text: &str) -> i32 {
    let width: i32 = text.bytes().map(|byte| font.advance_width(byte)).sum();
    if width > 0 {
        (width - i32::from(font.horizontal_spacing)).max(0)
    } else {
        0
    }
}

fn draw_fnt_text_raw(
    out: &mut [u8],
    width: i32,
    height: i32,
    font: &cg_asset::FntFont,
    x: i32,
    baseline_y: i32,
    text: &str,
    ramp: &[u8; 24],
) {
    let cell_top = font.cell_top_for_baseline(baseline_y);
    let mut cursor_x = x;
    for byte in text.bytes() {
        if let Some(glyph) = font.glyph(byte) {
            let top = cell_top + i32::from(glyph.y_offset);
            for row in 0..glyph.rows as usize {
                for col in 0..glyph.width as usize {
                    let intensity = glyph.pixel(col, row);
                    if intensity == 0 {
                        continue;
                    }
                    // FONTMGR color escapes load a small indirection table
                    // for sub-4bpp fonts: intensity 1 uses ramp[1], 2 uses
                    // ramp[9], and 3 writes palette zero (the glyph outline).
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
                    let xx = cursor_x + col as i32;
                    let yy = top + row as i32;
                    if xx >= 0 && yy >= 0 && xx < width && yy < height {
                        out[yy as usize * width as usize + xx as usize] = pen;
                    }
                }
            }
        }
        cursor_x += font.advance_width(byte);
    }
}

/// State-column text for OPTIONS/DETAIL rows: (label, engaged). Game rows
/// return `None` - they carry no variable state.
fn option_state_text(command: PauseCommand, options: &OptionsState) -> Option<(String, bool)> {
    fn onoff(value: bool) -> (String, bool) {
        let text = if value { "ON" } else { "OFF" };
        (text.to_string(), value)
    }
    fn level(value: u8) -> (String, bool) {
        (value.min(7).to_string(), value != 0)
    }
    match command {
        PauseCommand::ToggleFlightModel => Some((
            (if options.advanced_flight {
                "ADV"
            } else {
                "EASY"
            })
            .to_string(),
            options.advanced_flight,
        )),
        PauseCommand::ToggleHoverHold => Some(onoff(options.hover_hold)),
        PauseCommand::ToggleVerticalStabilizer => Some(onoff(options.vertical_stabilizer)),
        PauseCommand::ToggleOvertorqueLimiter => Some(onoff(options.overtorque_limiter)),
        PauseCommand::ToggleInvertPitch => Some(onoff(options.invert_pitch)),
        PauseCommand::ToggleInvertRoll => Some(onoff(options.invert_roll)),
        PauseCommand::ToggleInvertYaw => Some(onoff(options.invert_yaw)),
        PauseCommand::ToggleFantailMix => Some(onoff(options.fantail_mix)),
        PauseCommand::ToggleCyclicLimit => Some(onoff(options.cyclic_limit)),
        PauseCommand::ToggleSeeBladesFromInside => Some(onoff(options.see_blades_from_inside)),
        PauseCommand::AdjustSoundVolume(_) => Some(level(options.sound_volume)),
        PauseCommand::AdjustInGameMusic(_) => Some(level(options.in_game_music)),
        PauseCommand::AdjustMenuMusic(_) => Some(level(options.menu_music)),
        PauseCommand::AdjustSfxCategory(SfxCategory::Rotor, _) => Some(level(options.rotor_trim)),
        PauseCommand::AdjustSfxCategory(SfxCategory::Weapons, _) => {
            Some(level(options.weapons_trim))
        }
        PauseCommand::AdjustSfxCategory(SfxCategory::Explosions, _) => {
            Some(level(options.explosions_trim))
        }
        PauseCommand::AdjustSfxCategory(SfxCategory::Speech, _) => Some(level(options.speech_trim)),
        PauseCommand::AdjustSfxCategory(SfxCategory::Effects, _) => {
            Some(level(options.effects_trim))
        }
        PauseCommand::AdjustResolution(_) => Some((
            format!("{}X{}", options.resolution_width, options.resolution_height),
            true,
        )),
        PauseCommand::ToggleFullScreen => Some(onoff(options.fullscreen)),
        PauseCommand::AdjustGamma(_) => Some(level(options.gamma_index)),
        PauseCommand::CycleRenderer => Some((options.renderer_mode.label().to_string(), true)),
        PauseCommand::AdjustMsaa(_) => {
            let mode = options
                .gpu_msaa
                .supported_fallback(options.msaa_2x_supported, options.msaa_4x_supported);
            Some((mode.label().to_string(), mode != crate::config_store::GpuMsaaMode::Off))
        }
        PauseCommand::ToggleFxaa => Some(onoff(options.gpu_fxaa)),
        PauseCommand::AdjustTerrainDistance(_) => Some((
            render_distance_level_label(options.terrain_distance_level).to_string(),
            options.terrain_distance_level != 0,
        )),
        PauseCommand::AdjustObjectDistance(_) => Some((
            render_distance_level_label(options.object_distance_level).to_string(),
            options.object_distance_level != 0,
        )),
        // CHEATS one-shot rows carry no variable state; the state column
        // shows the typed chat-line phrase that shares this tag's effect,
        // rendered dim because it is reference text rather than a live
        // value.
        PauseCommand::ApplyCheat(tag) => Some((cheat_phrase_text(tag).to_string(), false)),
        // Toggleable rows show engagement: ON in the engaged ramp while the
        // effect is active, the dim typed phrase otherwise - the row is both
        // the control and the reference for how to type it.
        PauseCommand::ToggleCheat(tag) => {
            let active = match tag {
                4 => options.cheat_freeze_active,
                5 => options.cheat_invisible_active,
                7 => options.cheat_mercenary_active,
                _ => false,
            };
            if active {
                Some(onoff(true))
            } else {
                Some((cheat_phrase_text(tag).to_string(), false))
            }
        }
        _ => None,
    }
}

/// The typed chat-line phrase behind one oracle cheat command tag, shown by
/// the CHEATS rows as reference text.
fn cheat_phrase_text(tag: u8) -> &'static str {
    match tag {
        1 => "fixme",
        2 => "loadme",
        3 => "pigsoink",
        4 => "imacow",
        5 => "imarat",
        6 => "harmony",
        7 => "6969",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_input(key: cg_shell::Key) -> InputState {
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

    const NO_MOUSE: cg_shell::MouseState = cg_shell::MouseState {
        position: None,
        buttons: 0,
        press_edges: 0,
        release_edges: 0,
        wheel: (0, 0),
    };

    fn options() -> OptionsState {
        OptionsState {
            advanced_flight: false,
            hover_hold: false,
            vertical_stabilizer: false,
            overtorque_limiter: false,
            invert_pitch: false,
            invert_roll: false,
            invert_yaw: false,
            fantail_mix: false,
            cyclic_limit: false,
            see_blades_from_inside: false,
            sound_volume: 5,
            in_game_music: 2,
            menu_music: 3,
            resolution_width: 640,
            resolution_height: 400,
            fullscreen: false,
            gamma_index: GAMMA_INDEX_DEFAULT,
            renderer_mode: crate::config_store::RendererMode::CpuOriginal,
            gpu_msaa: crate::config_store::GpuMsaaMode::Off,
            msaa_2x_supported: false,
            msaa_4x_supported: true,
            gpu_fxaa: false,
            terrain_distance_level: 0,
            object_distance_level: 0,
            multiplayer: false,
            recording_available: false,
            playback_active: false,
            rotor_trim: 7,
            weapons_trim: 6,
            explosions_trim: 7,
            speech_trim: 7,
            effects_trim: 7,
            cheat_freeze_active: false,
            cheat_invisible_active: false,
            cheat_mercenary_active: false,
        }
    }

    #[test]
    fn game_items_are_oracle_ordered_functional_subset() {
        assert_eq!(GAME_ITEMS[0].token, "_ESC");
        assert_eq!(GAME_ITEMS[1].token, "RMIS");
        assert_eq!(GAME_ITEMS[2].token, "REVP");
        assert_eq!(GAME_ITEMS[3].token, "TAKE");
        assert_eq!(GAME_ITEMS[4].token, "ABOU");
        assert_eq!(GAME_ITEMS[5].token, "ABRT");
        assert_eq!(GAME_ITEMS[6].token, "DISC");
        assert_eq!(GAME_ITEMS[7].token, "EXIT");
        assert!(
            !(GAME_ITEMS[6].visible)(&options()),
            "DISC is gated on the multiplayer options bit"
        );
        let mut mp_options = options();
        mp_options.multiplayer = true;
        assert!((GAME_ITEMS[6].visible)(&mp_options));
        assert!(
            !(GAME_ITEMS[2].visible)(&options()),
            "REVP is hidden until recording payload exists"
        );
        let mut recording_options = options();
        recording_options.recording_available = true;
        assert!((GAME_ITEMS[2].visible)(&recording_options));
        assert!(
            !(GAME_ITEMS[3].visible)(&recording_options),
            "TAKE follows active playback, not mere recording availability"
        );
        recording_options.playback_active = true;
        assert!((GAME_ITEMS[3].visible)(&recording_options));
    }

    #[test]
    fn playback_rows_dispatch_revp_and_take_when_visible() {
        let keybinds = Keybinds::defaults();
        let enter = key_input(cg_shell::Key::Enter);
        let down = key_input(cg_shell::Key::ArrowDown);

        let mut recording_options = options();
        recording_options.recording_available = true;
        let mut overlay = PauseOverlay::default();
        overlay.update(&empty_input(), &keybinds, &recording_options, &NO_MOUSE);
        for _ in 0..3 {
            overlay.update(&down, &keybinds, &recording_options, &NO_MOUSE);
        }
        assert_eq!(
            overlay.update(&enter, &keybinds, &recording_options, &NO_MOUSE),
            PauseCommand::MissionPlayback,
            "third Game row is REVP when TAKE is hidden"
        );

        recording_options.playback_active = true;
        let mut overlay = PauseOverlay::default();
        overlay.update(&empty_input(), &keybinds, &recording_options, &NO_MOUSE);
        for _ in 0..4 {
            overlay.update(&down, &keybinds, &recording_options, &NO_MOUSE);
        }
        assert_eq!(
            overlay.update(&enter, &keybinds, &recording_options, &NO_MOUSE),
            PauseCommand::TakeoverPlayback,
            "the visible TAKE row sits between REVP and ABOU"
        );
    }

    #[test]
    fn about_row_opens_a_modal_until_a_keypress_or_click() {
        let keybinds = Keybinds::defaults();
        let mut overlay = PauseOverlay::default();
        // BAR0 opens on the tab bar; the first Down enters Game row 0 and
        // two more reach the ABOU row.
        overlay.update(&empty_input(), &keybinds, &options(), &NO_MOUSE);
        for _ in 0..3 {
            overlay.update(
                &key_input(cg_shell::Key::ArrowDown),
                &keybinds,
                &options(),
                &NO_MOUSE,
            );
        }
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::Enter),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::None,
            "ABOU is consumed inside the overlay, never a host command"
        );
        assert!(overlay.about, "ABOU latches the overlay's about modal");
        // While modal, input is swallowed and nothing dispatches.
        let empty = empty_input();
        assert_eq!(
            overlay.update(&empty, &keybinds, &options(), &NO_MOUSE),
            PauseCommand::None
        );
        assert!(overlay.about);
        // Any key press returns to the submenu.
        overlay.update(
            &key_input(cg_shell::Key::Space),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert!(!overlay.about);
    }

    #[test]
    fn minus_and_plus_keys_drive_directional_rows() {
        let keybinds = Keybinds::defaults();
        let mut overlay = PauseOverlay::default();
        // Walk the bar to Detail (index 3): the first Down enters row 0
        // (the blade toggle), the second reaches Sound Volume - a `|X+n`
        // cyclic variable.
        overlay.category = 3;
        for _ in 0..2 {
            overlay.update(
                &key_input(cg_shell::Key::ArrowDown),
                &keybinds,
                &options(),
                &NO_MOUSE,
            );
        }
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::NumpadSubtract),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::AdjustSoundVolume(false)
        );
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::Minus),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::AdjustSoundVolume(false)
        );
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::NumpadAdd),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::AdjustSoundVolume(true)
        );
        // '-' on a non-directional row: jump the bar back to the Game
        // cell, whose highlighted row 0 (Exit Menu) is not directional.
        overlay.category = 0;
        overlay.item = Some(0);
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::NumpadSubtract),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::None,
            "'-' does not navigate rows it cannot decrement"
        );
    }

    #[test]
    fn tab_and_item_focus_split_horizontal_navigation() {
        let keybinds = Keybinds::defaults();
        let mut overlay = PauseOverlay::default();
        // BAR0 opens on the tab bar with the remembered Game row at 0.
        assert_eq!(overlay.focus, MenuFocus::Category);
        assert_eq!(overlay.item, Some(0));

        // Down enters the submenu without moving off row 0; further vertical
        // moves navigate rows, and Up from row 0 returns to the tab bar.
        overlay.update(
            &key_input(cg_shell::Key::ArrowDown),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.focus, MenuFocus::Item);
        assert_eq!(overlay.item, Some(0));
        overlay.update(
            &key_input(cg_shell::Key::ArrowDown),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.item, Some(1));
        overlay.update(
            &key_input(cg_shell::Key::ArrowUp),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.item, Some(0));
        overlay.update(
            &key_input(cg_shell::Key::ArrowUp),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.focus, MenuFocus::Category);
        assert_eq!(overlay.item, Some(0));

        // Up on the tab bar enters the submenu at its last visible row
        // (DISC is gated off, so Game's bottom row is EXIT at index 4).
        overlay.update(
            &key_input(cg_shell::Key::ArrowUp),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.focus, MenuFocus::Item);
        assert_eq!(overlay.item, Some(4));
        // Down wraps to row 0 and Up returns to the tab bar for the
        // horizontal-navigation checks below.
        overlay.update(
            &key_input(cg_shell::Key::ArrowDown),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.item, Some(0));
        overlay.update(
            &key_input(cg_shell::Key::ArrowUp),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.focus, MenuFocus::Category);
        assert_eq!(overlay.item, Some(0));

        // Bar focus owns Left/Right: they step categories and reset the row.
        overlay.update(
            &key_input(cg_shell::Key::ArrowRight),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.category, 1);
        assert_eq!(overlay.item, Some(0));
        assert_eq!(overlay.focus, MenuFocus::Category);
        overlay.update(
            &key_input(cg_shell::Key::ArrowLeft),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(overlay.category, 0);
        assert_eq!(overlay.item, Some(0));

        // Enter on the bar enters item focus; a second Enter activates the
        // remembered row's token.
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::Enter),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::None
        );
        assert_eq!(overlay.focus, MenuFocus::Item);
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::Enter),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::Resume
        );
    }

    #[test]
    fn item_focus_arrows_adjust_values_without_switching_tabs() {
        let keybinds = Keybinds::defaults();
        let mut overlay = PauseOverlay::default();

        // DETAIL row 1 is Sound Volume: Left decrements, Right increments,
        // and neither moves the category.
        overlay.category = 3;
        overlay.item = Some(1);
        overlay.focus = MenuFocus::Item;
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::ArrowRight),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::AdjustSoundVolume(true)
        );
        assert_eq!(overlay.category, 3);
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::ArrowLeft),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::AdjustSoundVolume(false)
        );
        assert_eq!(overlay.category, 3);

        // Two-state rows treat either horizontal direction as the toggle.
        overlay.category = 2;
        overlay.item = Some(0);
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::ArrowRight),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::ToggleFlightModel
        );
        assert_eq!(overlay.category, 2);

        // One-shot rows do not fire from horizontal navigation.
        overlay.category = 0;
        overlay.item = Some(1);
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::ArrowRight),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::None
        );
        assert_eq!(overlay.category, 0);
        assert_eq!(overlay.item, Some(1));
    }

    #[test]
    fn pad_bumpers_step_tabs_and_dpad_adjusts_values() {
        let keybinds = Keybinds::defaults();
        let mut overlay = PauseOverlay::default();
        let idle = InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        let edges = |tab_left, tab_right, left, right| input::MenuPadEdges {
            tab_left,
            tab_right,
            left,
            right,
            ..Default::default()
        };
        let update = |overlay: &mut PauseOverlay, pad: input::MenuPadEdges| {
            overlay.update_with_pad(&idle, &keybinds, &options(), &NO_MOUSE, Some(pad))
        };

        // Shoulder buttons own tab steps and keep bar focus on the tab bar.
        assert_eq!(
            update(&mut overlay, edges(false, true, false, false)),
            PauseCommand::None
        );
        assert_eq!(overlay.category, 1);
        assert_eq!(overlay.focus, MenuFocus::Category);
        assert_eq!(overlay.item, Some(0));
        assert_eq!(
            update(&mut overlay, edges(true, false, false, false)),
            PauseCommand::None
        );
        assert_eq!(overlay.category, 0);

        // The D-pad's horizontal pair steps tabs on the bar exactly like
        // the keyboard arrows, keeping bar focus and resetting the row.
        overlay.category = 3;
        overlay.item = Some(1);
        overlay.focus = MenuFocus::Category;
        assert_eq!(
            update(&mut overlay, edges(false, false, false, true)),
            PauseCommand::None
        );
        assert_eq!(overlay.category, 4);
        assert_eq!(overlay.focus, MenuFocus::Category);
        assert_eq!(overlay.item, Some(0));
        assert_eq!(
            update(&mut overlay, edges(false, false, true, false)),
            PauseCommand::None
        );
        assert_eq!(overlay.category, 3);

        // Inside the submenu the same D-pad pair adjusts the highlighted
        // row's value instead of stepping tabs.
        overlay.item = Some(1);
        overlay.focus = MenuFocus::Item;
        assert_eq!(
            update(&mut overlay, edges(false, false, false, true)),
            PauseCommand::AdjustSoundVolume(true)
        );
        assert_eq!(overlay.focus, MenuFocus::Item);
        assert_eq!(overlay.category, 3);
        assert_eq!(
            update(&mut overlay, edges(false, false, true, false)),
            PauseCommand::AdjustSoundVolume(false)
        );
        assert_eq!(overlay.category, 3);

        // In item focus the bumpers still step tabs but keep submenu focus
        // so the next D-pad horizontal press adjusts the new row 0.
        overlay.category = 3;
        overlay.item = Some(1);
        overlay.focus = MenuFocus::Item;
        assert_eq!(
            update(&mut overlay, edges(false, true, false, false)),
            PauseCommand::None
        );
        assert_eq!(overlay.category, 4);
        assert_eq!(overlay.focus, MenuFocus::Item);
        assert_eq!(overlay.item, Some(0));
    }

    #[test]
    fn dispatch_resolves_oracle_dwords() {
        let overlay = PauseOverlay::default();
        assert_eq!(
            overlay.dispatch.lookup("_ESC"),
            Some(&PauseCommand::Resume),
            "_ESC dword 0x5f455343 routes to resume"
        );
        assert_eq!(
            overlay.dispatch.lookup("RMIS"),
            Some(&PauseCommand::Restart)
        );
        assert_eq!(
            overlay.dispatch.lookup("ABRT"),
            Some(&PauseCommand::EndMission)
        );
        assert_eq!(
            overlay.dispatch.lookup("EXIT"),
            Some(&PauseCommand::ExitGame)
        );
        assert_eq!(
            overlay.item_count(),
            41,
            "retail X=0 hides the final BAR5 category; the host-only Cheats rows are visible"
        );
        assert_eq!(
            overlay.dispatch.lookup("MSAA"),
            Some(&PauseCommand::AdjustMsaa(true)),
            "the host-only BAR6 MSAA row dispatches through the same table"
        );
        assert_eq!(
            overlay.dispatch.lookup("FXAA"),
            Some(&PauseCommand::ToggleFxaa),
            "the host-only BAR6 FXAA row dispatches through the same table"
        );
        assert_eq!(
            overlay.dispatch.lookup("Y.4"),
            Some(&PauseCommand::ToggleSeeBladesFromInside),
            "BAR2 blade row routes through the retail `|Y.4` variable identity"
        );
        assert_eq!(
            overlay.dispatch.lookup("SNDV"),
            Some(&PauseCommand::AdjustSoundVolume(true)),
            "BAR2 sound row routes to the persisted G control"
        );
        assert_eq!(
            overlay.dispatch.lookup("REND"),
            Some(&PauseCommand::CycleRenderer),
            "the host-only BAR6 renderer row dispatches through the same table"
        );
    }

    #[test]
    fn edit_category_is_suffix_gated_on_x_bit_zero() {
        let hidden = PauseOverlay::new(false);
        assert_eq!(hidden.categories().len(), 6);
        assert_eq!(hidden.categories().last().unwrap().label, " Cheats ");

        let enabled = PauseOverlay::new(true);
        assert_eq!(enabled.categories().len(), 7);
        assert_eq!(enabled.categories().last().unwrap().label, " Edit ");
        assert_eq!(enabled.item_count(), 44);
        assert_eq!(
            enabled.dispatch.lookup("SMIS"),
            Some(&PauseCommand::SaveMissionObjects),
            "SMIS dword 0x534d4953 routes to the .POS writer request"
        );
        assert_eq!(
            enabled.dispatch.lookup("SWIN"),
            Some(&PauseCommand::SetWinFlag),
            "SWIN dword 0x5357494e routes to the direct win latch"
        );
        assert_eq!(
            enabled.dispatch.lookup("EASY"),
            Some(&PauseCommand::EnableEasyFlightBits),
            "EASY dword 0x45415359 routes to the oracle 0x3b assist preset"
        );
        assert_eq!(
            enabled.dispatch.lookup("FLGT"),
            Some(&PauseCommand::ToggleFlightModel),
            "BAR4 variable-I row uses a distinct internal handle rather than EASY"
        );
    }

    #[test]
    fn cheats_category_dispatches_oracle_tags() {
        let keybinds = Keybinds::defaults();
        let mut overlay = PauseOverlay::default();
        // Cheats is the second-to-last bar cell, ahead of the gated EDIT
        // suffix. Down enters row 0, Repair Damage (oracle tag 1).
        overlay.category = 5;
        overlay.update(
            &key_input(cg_shell::Key::ArrowDown),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        overlay.update(&empty_input(), &keybinds, &options(), &NO_MOUSE);
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::Enter),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::ApplyCheat(1),
            "Repair Damage activates oracle cheat tag 1"
        );
        // Two downs reach Max Ammo (tag 3); the overlay stays open after
        // activation so rows can be applied in sequence.
        overlay.update(
            &key_input(cg_shell::Key::ArrowDown),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        overlay.update(
            &key_input(cg_shell::Key::ArrowDown),
            &keybinds,
            &options(),
            &NO_MOUSE,
        );
        assert_eq!(
            overlay.update(
                &key_input(cg_shell::Key::Enter),
                &keybinds,
                &options(),
                &NO_MOUSE,
            ),
            PauseCommand::ApplyCheat(3)
        );
        for (token, command) in [
            ("FIXM", PauseCommand::ApplyCheat(1)),
            ("REAR", PauseCommand::ApplyCheat(2)),
            ("OVRK", PauseCommand::ApplyCheat(3)),
            ("FRZT", PauseCommand::ToggleCheat(4)),
            ("INVS", PauseCommand::ToggleCheat(5)),
            ("GPSH", PauseCommand::ApplyCheat(6)),
            ("MERC", PauseCommand::ToggleCheat(7)),
        ] {
            assert_eq!(
                overlay.dispatch.lookup(token),
                Some(&command),
                "host token {token} routes to its oracle cheat command"
            );
        }
        // One-shot rows show the typed phrase as dim reference text;
        // toggleable rows show it only while disengaged.
        assert_eq!(
            option_state_text(PauseCommand::ApplyCheat(6), &options()),
            Some(("harmony".to_string(), false))
        );
        assert_eq!(
            option_state_text(PauseCommand::ToggleCheat(4), &options()),
            Some(("imacow".to_string(), false))
        );
        let mut engaged = options();
        engaged.cheat_freeze_active = true;
        assert_eq!(
            option_state_text(PauseCommand::ToggleCheat(4), &engaged),
            Some(("ON".to_string(), true)),
            "an engaged toggle row displays ON instead of the phrase"
        );
    }

    #[test]
    fn options_state_column_reflects_snapshot() {
        let options = OptionsState {
            advanced_flight: true,
            hover_hold: false,
            vertical_stabilizer: true,
            overtorque_limiter: false,
            invert_pitch: false,
            invert_roll: false,
            invert_yaw: true,
            fantail_mix: false,
            cyclic_limit: true,
            see_blades_from_inside: true,
            sound_volume: 5,
            in_game_music: 2,
            menu_music: 3,
            resolution_width: 640,
            resolution_height: 400,
            fullscreen: false,
            gamma_index: GAMMA_INDEX_DEFAULT,
            renderer_mode: crate::config_store::RendererMode::Gpu,
            gpu_msaa: crate::config_store::GpuMsaaMode::X2,
            msaa_2x_supported: true,
            msaa_4x_supported: true,
            gpu_fxaa: false,
            terrain_distance_level: 6,
            object_distance_level: 3,
            multiplayer: false,
            recording_available: false,
            playback_active: false,
            rotor_trim: 7,
            weapons_trim: 6,
            explosions_trim: 7,
            speech_trim: 7,
            effects_trim: 7,
            cheat_freeze_active: false,
            cheat_invisible_active: false,
            cheat_mercenary_active: false,
        };
        assert_eq!(
            option_state_text(PauseCommand::ToggleFlightModel, &options),
            Some(("ADV".to_string(), true))
        );
        assert_eq!(
            option_state_text(PauseCommand::ToggleHoverHold, &options),
            Some(("OFF".to_string(), false))
        );
        assert_eq!(
            option_state_text(PauseCommand::ToggleVerticalStabilizer, &options),
            Some(("ON".to_string(), true))
        );
        assert_eq!(
            option_state_text(PauseCommand::ToggleSeeBladesFromInside, &options),
            Some(("ON".to_string(), true))
        );
        assert_eq!(
            option_state_text(PauseCommand::AdjustSoundVolume(true), &options),
            Some(("5".to_string(), true))
        );
        assert_eq!(
            option_state_text(
                PauseCommand::AdjustSfxCategory(SfxCategory::Weapons, true),
                &options
            ),
            Some(("6".to_string(), true))
        );
        assert_eq!(
            option_state_text(PauseCommand::CycleRenderer, &options),
            Some(("GPU".to_string(), true))
        );
        for (mode, label) in [
            (crate::config_store::RendererMode::CpuOriginal, "CPU (Original)"),
            (crate::config_store::RendererMode::CpuEnhanced, "CPU Enhanced"),
        ] {
            let cpu_options = OptionsState {
                renderer_mode: mode,
                ..options
            };
            assert_eq!(
                option_state_text(PauseCommand::CycleRenderer, &cpu_options),
                Some((label.to_string(), true)),
                "every renderer mode is an active tri-state value, not a disabled boolean state"
            );
        }
        assert_eq!(option_state_text(PauseCommand::Resume, &options), None);
    }
}
