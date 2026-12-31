//! Host-side `comanche.cfg` persistence.
//!
//! cg-core owns the exact text-transform model; this module owns process-local
//! file IO. Writes are read-modify-write updates so comments, ordering, and
//! host extension keys unknown to the current binary survive menu edits.

use cg_core::config::{self, KeybindSpec};
use cg_core::{Config, FlightModel, FlightTuning, Keybinds};
use std::io;
use std::path::{Path, PathBuf};

pub(crate) const CONFIG_FILENAME: &str = "comanche.cfg";

/// Process-local directories used by portable install resolution. Reading
/// them here keeps `current_dir`/`current_exe` policy out of gameplay and
/// presentation call sites.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessPaths {
    pub working_dir: PathBuf,
    pub executable_dir: PathBuf,
}

pub(crate) fn process_paths() -> ProcessPaths {
    let working_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let executable_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| working_dir.clone());
    ProcessPaths {
        working_dir,
        executable_dir,
    }
}

/// Resolved configuration-file location. `base_dir` is the directory that
/// install-relative values inside the file use: the config file's parent
/// once a file is selected, or the executable directory when ordinary
/// discovery found no file, matching the portable install layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigLocation {
    pub path: PathBuf,
    pub base_dir: PathBuf,
    pub exists: bool,
}

fn location_with_base(path: PathBuf, base_dir: PathBuf, exists: bool) -> ConfigLocation {
    ConfigLocation {
        path,
        base_dir,
        exists,
    }
}

fn location_for(path: PathBuf, exists: bool) -> ConfigLocation {
    let base_dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    location_with_base(path, base_dir, exists)
}

/// Resolve a config-file value relative to the config file's directory.
/// Absolute values are preserved exactly under the host platform's path
/// rules; process output arguments do not use this helper.
pub(crate) fn resolve_config_relative_path(base_dir: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

/// Resolve `[assets] dir` when present. The key is install data rather
/// than a process output path, so relative values are anchored to the
/// config file that supplied them.
pub(crate) fn configured_asset_dir(
    config: Option<&cg_core::Config>,
    config_base_dir: &Path,
) -> Option<PathBuf> {
    config
        .and_then(|config| config.get("assets", "dir"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| resolve_config_relative_path(config_base_dir, value))
}

fn config_override_arg(args: &[String]) -> Option<&str> {
    for (index, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix("--config=") {
            return Some(value);
        }
        if arg == "--config" {
            return args.get(index + 1).map(String::as_str);
        }
    }
    None
}

/// Remove the global config-file selector before positional subcommand
/// parsing. Both `--config PATH` and `--config=PATH` may appear anywhere in
/// the invocation without shifting the legacy positional arguments.
pub fn args_without_config_override(args: &[String]) -> Vec<String> {
    let mut stripped = Vec::with_capacity(args.len());
    let mut skip_value = false;
    for arg in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if arg == "--config" {
            skip_value = true;
            continue;
        }
        if arg.starts_with("--config=") {
            continue;
        }
        stripped.push(arg.clone());
    }
    stripped
}

fn looks_like_portable_install(dir: &Path, exists: impl Fn(&Path) -> bool) -> bool {
    ["Cgold.pff", "CGOLD.PFF", "Resource.pff", "RESOURCE.PFF"]
        .iter()
        .any(|name| exists(&dir.join(name)))
}

fn resolve_config_location_from(
    args: &[String],
    paths: &ProcessPaths,
    exists: impl Fn(&Path) -> bool,
) -> ConfigLocation {
    if let Some(raw) = config_override_arg(args) {
        let explicit = resolve_config_relative_path(&paths.working_dir, raw);
        let explicit_exists = exists(&explicit);
        return location_for(explicit, explicit_exists);
    }
    let executable_copy = paths.executable_dir.join(CONFIG_FILENAME);
    if exists(&executable_copy) {
        return location_for(executable_copy, true);
    }
    let working_copy = paths.working_dir.join(CONFIG_FILENAME);
    if exists(&working_copy) {
        return location_for(working_copy, true);
    }
    let write_path = if looks_like_portable_install(&paths.executable_dir, &exists) {
        executable_copy
    } else {
        working_copy
    };
    // Config-relative defaults are install-oriented even when the first
    // write target is the compatibility working-directory location.
    location_with_base(write_path, paths.executable_dir.clone(), false)
}

/// Resolve the one configuration path used by every read and write in this
/// process. An explicit `--config` selects its exact file. Otherwise
/// existing files win in executable-directory then working-directory order.
/// When none exists, portable installs write beside the executable and other
/// invocations preserve the legacy working-directory target; in either case
/// the executable directory is the base for config-relative defaults.
pub(crate) fn config_location() -> ConfigLocation {
    let args: Vec<String> = std::env::args().collect();
    resolve_config_location_from(&args, &process_paths(), crate::storage::path_is_file)
}

fn load_config_file(path: &Path) -> Option<Config> {
    let text = crate::storage::read_file_to_string(path).ok()?;
    Some(Config::parse(&text))
}

/// A parsed config together with the location contract that produced it.
/// Scalar consumers use `config`; path-valued keys also need `location`'s
/// base directory.
pub(crate) struct LoadedConfig {
    pub location: ConfigLocation,
    pub config: Option<Config>,
}

pub(crate) fn load_host_config() -> LoadedConfig {
    let location = config_location();
    let config = load_config_file(&location.path);
    LoadedConfig { location, config }
}

/// Read the resolved config document from disk. A missing/unreadable file
/// is `None`, which every consumer treats as "use oracle defaults".
pub(crate) fn load_config() -> Option<Config> {
    let location = config_location();
    load_config_file(&location.path)
}

fn write_config_edits_to(path: &Path, edits: &[(&str, &str, &str)]) -> io::Result<()> {
    let original = crate::storage::read_file_to_string(path).unwrap_or_default();
    let updated = config::update_text(&original, edits);
    crate::storage::write_file(path, updated.as_bytes())
}

pub(crate) fn write_config_edits(edits: &[(&str, &str, &str)]) -> io::Result<()> {
    write_config_edits_to(&config_location().path, edits)
}

fn bool_text(value: bool) -> String {
    if value { "true" } else { "false" }.to_string()
}

/// Persist the complete control-facing configuration layer. Keybinds are the
/// authoritative extended host configuration rather than a save-file image:
/// every bindable action is written explicitly, so menu rebinding cannot
/// silently drop extensibility rows that are absent from the oracle's fixed
/// option set. Flight options write to `[flight-assists]` and inversion to
/// `[controls]` - the canonical sections matching the Options menu pages;
/// legacy `[flight]`/`[assist]`/`[axes]` keys in old files are never
/// rewritten but remain readable as migration sources.
pub(crate) fn persist_control_configuration(
    keybinds: &Keybinds,
    tuning: &FlightTuning,
) -> io::Result<()> {
    let mut owned: Vec<(String, String, String)> = Vec::new();
    owned.push((
        "flight-assists".to_string(),
        "flight_model".to_string(),
        match tuning.flight_model {
            FlightModel::Easy => "easy",
            FlightModel::Advanced => "advanced",
        }
        .to_string(),
    ));
    owned.push((
        "flight-assists".to_string(),
        "fantail_mix_cyclic".to_string(),
        bool_text(tuning.assists.fantail_mix_cyclic),
    ));
    owned.push((
        "flight-assists".to_string(),
        "limit_cyclic_range".to_string(),
        bool_text(tuning.assists.limit_cyclic_range),
    ));
    owned.push((
        "flight-assists".to_string(),
        "limit_collective_overtorque".to_string(),
        bool_text(tuning.assists.limit_collective_overtorque),
    ));
    owned.push((
        "flight-assists".to_string(),
        "hover_hold".to_string(),
        bool_text(tuning.assists.hover_hold),
    ));
    owned.push((
        "flight-assists".to_string(),
        "vertical_stabilizer".to_string(),
        bool_text(tuning.assists.vertical_stabilizer),
    ));
    owned.push((
        "controls".to_string(),
        "invert_pitch".to_string(),
        bool_text(keybinds.invert_pitch),
    ));
    owned.push((
        "controls".to_string(),
        "invert_roll".to_string(),
        bool_text(keybinds.invert_roll),
    ));
    owned.push((
        "controls".to_string(),
        "invert_yaw".to_string(),
        bool_text(keybinds.invert_yaw),
    ));
    for spec in config::KEYBIND_SPECS {
        let KeybindSpec {
            action, section, ..
        } = *spec;
        owned.push((
            section.to_string(),
            action.to_string(),
            keybinds.binding_text(action),
        ));
    }
    let edits: Vec<(&str, &str, &str)> = owned
        .iter()
        .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
        .collect();
    write_config_edits(&edits)
}

pub(crate) fn persist_resolution(width: usize, height: usize) -> io::Result<()> {
    let value = format!("{width}x{height}");
    write_config_edits(&[("video", "resolution", value.as_str())])
}

/// `[camera] see_blades_from_inside` - the host config mirror of oracle
/// Detail-menu variable `Y.4` (`DAT_00412644 & 0x10`).
pub(crate) const SEE_BLADES_FROM_INSIDE_KEY: &str = "see_blades_from_inside";

pub(crate) fn persist_see_blades_from_inside(enabled: bool) -> io::Result<()> {
    write_config_edits(&[(
        "camera",
        SEE_BLADES_FROM_INSIDE_KEY,
        bool_text(enabled).as_str(),
    )])
}

/// `[enhancements]` keys - the non-oracle host presets. Both default to
/// stock oracle behavior when absent; replay/oracle-comparison surfaces
/// never read this file for them (they take explicit opt-in flags instead).
/// Mission setup resolves the same keys through `Config::bool_or`, so this
/// module's reader/writer is the menu-side half of one shared contract.
pub(crate) const ENHANCED_ROCKETS_KEY: &str = "enhanced_rockets";
/// Player cannon target-leading preset: a non-oracle fire-control
/// enhancement that affects deterministic weapon behavior and therefore
/// follows the same replay/lobby authority rules as `enhanced_rockets`.
pub(crate) const ENHANCED_CANNON_KEY: &str = "enhanced_cannon";
/// Enhanced Hellfire guidance preset: player rounds launched from the
/// normal Hellfire slot use the retail GPS/Sidewinder fire-and-forget
/// guidance law. Loadout order, counts, capacities, and HUD naming stay on
/// the Hellfire path; no fixed cheat count is granted. This deterministic
/// gameplay enhancement follows the same replay/lobby authority rules.
pub(crate) const ENHANCED_HELLFIRES_KEY: &str = "enhanced_hellfires";

/// Effective `enhanced_cannon` toggle from a config file. Legacy migration:
/// the cannon toggle was `advanced_cannon` before the enhanced-family
/// naming consolidation; a config carrying only the old key still honors
/// the player's choice.
pub(crate) fn enhanced_cannon_from_config(config: &Config) -> bool {
    if config.get("enhancements", ENHANCED_CANNON_KEY).is_some() {
        config.bool_or("enhancements", ENHANCED_CANNON_KEY, false)
    } else {
        config.bool_or("enhancements", "advanced_cannon", false)
    }
}
/// Rocket burst-mode input preset. Unlike the gameplay enhancements above
/// this one never touches sim behavior: it is host input mapping that
/// reshapes the local trigger into ordinary oracle fire-event counts, so
/// recordings, multiplayer packing, and thin-client replication need no
/// wire or lobby authority for it. `1x` is stock-exact pass-through.
pub(crate) const ROCKET_BURST_MODE_KEY: &str = "rocket_burst_mode";
/// Legacy single-slider key. Read-only migration source: when a channel's
/// new key is absent the legacy level seeds it, but `persist_enhancements`
/// never rewrites this key - an existing user level survives untouched.
pub(crate) const ENHANCED_RENDER_DISTANCE_KEY: &str = "enhanced_render_distance";
/// Terrain channel of the split render-distance preset: scales the voxel
/// raycaster mip-quality scalar only.
pub(crate) const TERRAIN_DISTANCE_KEY: &str = "terrain_distance";
/// Object channel: scales object LOD transitions, the visibility cull
/// window, and the matching object fog range.
pub(crate) const OBJECT_DISTANCE_KEY: &str = "object_distance";
/// Interactive renderer selection key: `cpu`, `cpu-enhanced`, or `gpu`.
/// This is presentation-only: CPU Original remains the canonical
/// oracle/headless renderer while GPU is the preferred interactive default.
pub(crate) const RENDERER_KEY: &str = "renderer";
/// Legacy hardware world-renderer boolean. New configurations use
/// `renderer`; this key remains a read-only migration source when the
/// explicit renderer key is absent.
pub(crate) const GPU_RENDERER_KEY: &str = "gpu_renderer";

/// Interactive world-renderer backend selected by the Video options. GPU is
/// the preferred interactive default; CPU Original remains the canonical
/// oracle reference, and CPU Enhanced is an optional higher-precision
/// presentation variant. None of these modes changes simulation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RendererMode {
    CpuOriginal,
    CpuEnhanced,
    Gpu,
}

impl RendererMode {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "cpu" | "cpu-original" | "cpu_original" | "original" => Some(Self::CpuOriginal),
            "cpu-enhanced" | "cpu_enhanced" | "enhanced-cpu" | "enhanced_cpu" => {
                Some(Self::CpuEnhanced)
            }
            "gpu" | "hardware" => Some(Self::Gpu),
            _ => None,
        }
    }

    pub(crate) fn as_config_value(self) -> &'static str {
        match self {
            Self::CpuOriginal => "cpu",
            Self::CpuEnhanced => "cpu-enhanced",
            Self::Gpu => "gpu",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::CpuOriginal => "CPU (Original)",
            Self::CpuEnhanced => "CPU Enhanced",
            Self::Gpu => "GPU",
        }
    }

    pub(crate) fn cycle(self, forward: bool) -> Self {
        const MODES: [RendererMode; 3] = [
            RendererMode::CpuOriginal,
            RendererMode::CpuEnhanced,
            RendererMode::Gpu,
        ];
        let index = MODES.iter().position(|mode| *mode == self).unwrap_or(0) as i32;
        let count = MODES.len() as i32;
        MODES[(index + if forward { 1 } else { -1 }).rem_euclid(count) as usize]
    }
}

/// Read a graphics key from its canonical `[video]` home first, falling
/// back to the legacy `[enhancements]` section where pre-reorganization
/// configurations carry them. The legacy section is a read-only migration
/// source: persistence always writes `[video]`.
fn graphics_key<'a>(config: &'a Config, key: &str) -> Option<&'a str> {
    config
        .get("video", key)
        .or_else(|| config.get("enhancements", key))
}

/// Resolve the renderer mode from a parsed config. The explicit tri-state
/// key wins; when it is absent, the legacy boolean remains honored exactly
/// so existing `gpu_renderer = false` configurations still select the
/// oracle CPU renderer rather than being force-migrated.
pub(crate) fn renderer_mode_from_config(config: &Config) -> RendererMode {
    if let Some(value) = graphics_key(config, RENDERER_KEY) {
        if let Some(mode) = RendererMode::parse(value) {
            return mode;
        }
    }
    if config.get("enhancements", GPU_RENDERER_KEY).is_some() {
        if config.bool_or("enhancements", GPU_RENDERER_KEY, true) {
            RendererMode::Gpu
        } else {
            RendererMode::CpuOriginal
        }
    } else {
        RendererMode::Gpu
    }
}
/// Legacy boolean 4x MSAA toggle for the hardware world renderer. New
/// configs use `gpu_msaa`; this key remains a read-only migration source.
pub(crate) const GPU_ANTI_ALIASING_KEY: &str = "gpu_anti_aliasing";
/// Hardware world-renderer MSAA mode: `off`, `2x`, or `4x`.
pub(crate) const GPU_MSAA_KEY: &str = "gpu_msaa";
/// Hardware world-renderer FXAA post-process toggle.
pub(crate) const GPU_FXAA_KEY: &str = "gpu_fxaa";
/// Singleplayer roster-aircraft permission key. Unlike the other
/// enhancement toggles this one defaults ON: the roster is the shipped
/// singleplayer experience, and clearing it restores the stock
/// always-a-Comanche campaign. Singleplayer only - multiplayer aircraft
/// selection is the lobby's `allow_aircraft_selection` permission instead.
pub(crate) const ALLOW_AIRCRAFT_SELECTION_KEY: &str = "allow_aircraft_selection";

/// User-selectable MSAA mode for the hardware world renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GpuMsaaMode {
    Off,
    X2,
    X4,
}

impl GpuMsaaMode {
    pub(crate) fn sample_count(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::X2 => 2,
            Self::X4 => 4,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::X2 => "2X",
            Self::X4 => "4X",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "0" | "1" | "1x" | "false" | "no" => Some(Self::Off),
            "2" | "2x" => Some(Self::X2),
            "4" | "4x" | "on" | "true" | "yes" => Some(Self::X4),
            _ => None,
        }
    }

    pub(crate) fn as_config_value(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::X2 => "2x",
            Self::X4 => "4x",
        }
    }

    /// Runtime fallback for a hand-edited or migrated mode unsupported by the
    /// active presentation format: choose the nearest lower supported mode.
    pub(crate) fn supported_fallback(self, supports_2x: bool, supports_4x: bool) -> Self {
        match self {
            Self::Off => Self::Off,
            Self::X2 if supports_2x => Self::X2,
            Self::X2 => Self::Off,
            Self::X4 if supports_4x => Self::X4,
            Self::X4 if supports_2x => Self::X2,
            Self::X4 => Self::Off,
        }
    }

    /// Cycle through the modes available on the active presentation format.
    /// Unsupported sample counts are skipped rather than displayed.
    pub(crate) fn cycle(self, forward: bool, supports_2x: bool, supports_4x: bool) -> Self {
        let mut modes = Vec::with_capacity(3);
        modes.push(Self::Off);
        if supports_2x {
            modes.push(Self::X2);
        }
        if supports_4x {
            modes.push(Self::X4);
        }
        let current = self.supported_fallback(supports_2x, supports_4x);
        let index = modes
            .iter()
            .position(|mode| *mode == current)
            .unwrap_or(0) as i32;
        let count = modes.len() as i32;
        let next = if forward { index + 1 } else { index - 1 }.rem_euclid(count);
        modes[next as usize]
    }
}

/// Rocket burst-mode input preset. Host input mapping only: the mode
/// reshapes the local trigger into ordinary oracle fire-event counts before
/// recording/packing/stepping, so the deterministic sim, replays, and
/// multiplayer replication all observe plain input either way. `Single` is
/// stock-exact pass-through (including keyboard typematic); the burst modes
/// are edge-triggered one burst per trigger pull so typematic repeat cannot
/// re-fire them, and `Auto` sustains the oracle's one-per-tick ordnance
/// consumption rate while the trigger is held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RocketBurstMode {
    Single,
    Pair,
    Quad,
    Octet,
    Auto,
}

impl RocketBurstMode {
    pub(crate) const ALL: [RocketBurstMode; 5] = [
        RocketBurstMode::Single,
        RocketBurstMode::Pair,
        RocketBurstMode::Quad,
        RocketBurstMode::Octet,
        RocketBurstMode::Auto,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Single => "1X",
            Self::Pair => "2X",
            Self::Quad => "4X",
            Self::Octet => "8X",
            Self::Auto => "AUTO",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "1x" | "single" | "semi" | "off" => Some(Self::Single),
            "2" | "2x" | "pair" => Some(Self::Pair),
            "4" | "4x" | "quad" => Some(Self::Quad),
            "8" | "8x" | "octet" => Some(Self::Octet),
            "auto" | "full" | "fullauto" | "full-auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub(crate) fn as_config_value(self) -> &'static str {
        match self {
            Self::Single => "1x",
            Self::Pair => "2x",
            Self::Quad => "4x",
            Self::Octet => "8x",
            Self::Auto => "auto",
        }
    }

    /// Rockets queued per trigger-pull edge in the burst modes. `Single`
    /// passes raw press events through untouched and `Auto` is held-level
    /// driven, so neither has a per-edge count.
    pub(crate) fn burst_count(self) -> Option<u32> {
        match self {
            Self::Single | Self::Auto => None,
            Self::Pair => Some(2),
            Self::Quad => Some(4),
            Self::Octet => Some(8),
        }
    }

    pub(crate) fn cycle(self, forward: bool) -> Self {
        let index = Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0) as i32;
        let count = Self::ALL.len() as i32;
        Self::ALL[(index + if forward { 1 } else { -1 }).rem_euclid(count) as usize]
    }
}

/// Effective `[enhancements]` settings as the Options screen edits them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnhancementSettings {
    pub enhanced_rockets: bool,
    pub enhanced_cannon: bool,
    pub enhanced_hellfires: bool,
    /// Terrain Distance preset level, 0 (stock) through
    /// `crate::mission_objects::RENDER_DISTANCE_LEVEL_COUNT - 1`.
    pub terrain_distance_level: u8,
    /// Object Detail/Distance preset level, same scale as terrain.
    pub object_distance_level: u8,
    /// Interactive presentation renderer. GPU is on by default; CPU
    /// Original remains the canonical oracle reference.
    pub renderer_mode: RendererMode,
    /// MSAA mode in the hardware world renderer. Off by default.
    pub gpu_msaa: GpuMsaaMode,
    /// FXAA post-process in the hardware world renderer. Off by default.
    pub gpu_fxaa: bool,
    /// Singleplayer permission: the preflight aircraft page offers the
    /// roster's non-Comanche helicopters. On by default; off restores the
    /// stock always-a-Comanche campaign exactly, ignoring any configured
    /// selection.
    pub allow_aircraft_selection: bool,
    /// Rocket burst-mode input preset - host input mapping only, never a
    /// sim/lobby authority concern. Stock is `Single` (1x pass-through).
    pub rocket_burst_mode: RocketBurstMode,
}

impl EnhancementSettings {
    /// Shipping defaults: gameplay/render-distance enhancements off, the
    /// interactive GPU presentation backend on, and roster aircraft
    /// permission enabled.
    pub(crate) fn stock() -> Self {
        Self {
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            terrain_distance_level: 0,
            object_distance_level: 0,
            renderer_mode: RendererMode::Gpu,
            gpu_msaa: GpuMsaaMode::Off,
            gpu_fxaa: false,
            allow_aircraft_selection: true,
            rocket_burst_mode: RocketBurstMode::Single,
        }
    }

    /// Read the shared keys out of a parsed config document. Missing file,
    /// missing section, or missing keys all resolve to stock. Distance keys
    /// are integer levels; the legacy boolean spellings map `true` onto the
    /// level that reproduces the original on/off preset (2x range) and
    /// anything else onto stock.
    ///
    /// Migration: `terrain_distance`/`object_distance` are independent
    /// channels. A channel resolves its own key first - an explicit `0`
    /// counts as set - and only falls back to the legacy
    /// `enhanced_render_distance` level when its new key is absent, so a
    /// pre-split config seeds BOTH channels with the old slider position.
    pub(crate) fn from_config(config: Option<&Config>) -> Self {
        let Some(config) = config else {
            return Self::stock();
        };
        let legacy_level = render_distance_level_value(config, ENHANCED_RENDER_DISTANCE_KEY);
        let channel = |key: &str| {
            render_distance_level_value(config, key)
                .or(legacy_level)
                .unwrap_or(0)
        };
        Self {
            enhanced_rockets: config.bool_or("enhancements", ENHANCED_ROCKETS_KEY, false),
            enhanced_cannon: enhanced_cannon_from_config(config),
            enhanced_hellfires: config.bool_or("enhancements", ENHANCED_HELLFIRES_KEY, false),
            terrain_distance_level: channel(TERRAIN_DISTANCE_KEY),
            object_distance_level: channel(OBJECT_DISTANCE_KEY),
            renderer_mode: renderer_mode_from_config(config),
            gpu_msaa: graphics_key(config, GPU_MSAA_KEY)
                .and_then(GpuMsaaMode::parse)
                .unwrap_or(if config.bool_or("enhancements", GPU_ANTI_ALIASING_KEY, false) {
                    GpuMsaaMode::X4
                } else {
                    GpuMsaaMode::Off
                }),
            gpu_fxaa: graphics_key(config, GPU_FXAA_KEY)
                .map(|value| matches!(value.to_ascii_lowercase().as_str(), "true" | "yes" | "1" | "on"))
                .unwrap_or(false),
            allow_aircraft_selection: config.bool_or(
                "enhancements",
                ALLOW_AIRCRAFT_SELECTION_KEY,
                true,
            ),
            rocket_burst_mode: config
                .get("enhancements", ROCKET_BURST_MODE_KEY)
                .and_then(RocketBurstMode::parse)
                .unwrap_or(RocketBurstMode::Single),
        }
    }
}

/// Parse one render-distance level key: an integer level clamped to
/// `RENDER_DISTANCE_SCALE`, or the legacy boolean spellings (`true` = the
/// original 2x preset level).
/// `None` means the key is absent or unparseable.
fn render_distance_level_value(config: &Config, key: &str) -> Option<u8> {
    // `enhanced_render_distance` is legacy-only and never moved sections;
    // the split terrain/object channels read `[video]` first.
    let raw = if key == ENHANCED_RENDER_DISTANCE_KEY {
        config.get("enhancements", key)?
    } else {
        graphics_key(config, key)?
    };
    if let Ok(level) = raw.parse::<u8>() {
        return Some(level.min(crate::mission_objects::RENDER_DISTANCE_LEVEL_COUNT as u8 - 1));
    }
    if matches!(raw.to_ascii_lowercase().as_str(), "true" | "yes" | "on") {
        return Some(crate::mission_objects::RENDER_DISTANCE_LEGACY_TRUE_LEVEL);
    }
    if matches!(raw.to_ascii_lowercase().as_str(), "false" | "no" | "off") {
        return Some(0);
    }
    None
}

/// The `(section, key, value)` edits `persist_enhancements` applies -
/// exposed separately so tests can verify the transform without file IO.
pub(crate) fn enhancement_edits(settings: &EnhancementSettings) -> Vec<(String, String, String)> {
    vec![
        (
            "enhancements".to_string(),
            ENHANCED_ROCKETS_KEY.to_string(),
            bool_text(settings.enhanced_rockets),
        ),
        (
            "enhancements".to_string(),
            ENHANCED_CANNON_KEY.to_string(),
            bool_text(settings.enhanced_cannon),
        ),
        (
            "enhancements".to_string(),
            ENHANCED_HELLFIRES_KEY.to_string(),
            bool_text(settings.enhanced_hellfires),
        ),
        (
            "enhancements".to_string(),
            ALLOW_AIRCRAFT_SELECTION_KEY.to_string(),
            bool_text(settings.allow_aircraft_selection),
        ),
        (
            "enhancements".to_string(),
            ROCKET_BURST_MODE_KEY.to_string(),
            settings.rocket_burst_mode.as_config_value().to_string(),
        ),
        // Graphics keys write to their canonical `[video]` home; the
        // legacy `[enhancements]` copies in old files stay unread once the
        // canonical key exists. All `[video]` edits stay contiguous at the
        // end because `update_text` appends missing sections in edit order.
        (
            "video".to_string(),
            TERRAIN_DISTANCE_KEY.to_string(),
            settings.terrain_distance_level.to_string(),
        ),
        (
            "video".to_string(),
            OBJECT_DISTANCE_KEY.to_string(),
            settings.object_distance_level.to_string(),
        ),
        (
            "video".to_string(),
            RENDERER_KEY.to_string(),
            settings.renderer_mode.as_config_value().to_string(),
        ),
        (
            "video".to_string(),
            GPU_MSAA_KEY.to_string(),
            settings.gpu_msaa.as_config_value().to_string(),
        ),
        (
            "video".to_string(),
            GPU_FXAA_KEY.to_string(),
            bool_text(settings.gpu_fxaa),
        ),
    ]
}

/// Targeted single-key write for the in-flight burst-mode cycle keybind:
/// mid-mission the session holds no other live enhancement state, so the
/// full-block `persist_enhancements` would risk clobbering concurrent edits
/// with stale values. The one-key transform leaves everything else on disk
/// byte-identical.
pub(crate) fn persist_rocket_burst_mode(mode: RocketBurstMode) -> io::Result<()> {
    write_config_edits(&[(
        "enhancements",
        ROCKET_BURST_MODE_KEY,
        mode.as_config_value(),
    )])
}

/// Persist the enhancement settings through the same read-modify-write
/// transform as every other menu edit, so unrelated keys, comments, and
/// unknown host extensions survive. The legacy `enhanced_render_distance`
/// key is deliberately not rewritten: it remains as the read-only
/// migration source for configs that predate the terrain/object split.
pub(crate) fn persist_enhancements(settings: &EnhancementSettings) -> io::Result<()> {
    let owned = enhancement_edits(settings);
    let edits: Vec<(&str, &str, &str)> = owned
        .iter()
        .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
        .collect();
    write_config_edits(&edits)
}

/// Persist only the live presentation backend changed by BAR0's Renderer
/// row. This deliberately avoids rewriting the gameplay/render-distance
/// enhancement keys from a mission session that does not own their
/// interactive frontend state.
pub(crate) fn persist_renderer_mode(mode: RendererMode) -> io::Result<()> {
    write_config_edits(&[("video", RENDERER_KEY, mode.as_config_value())])
}

/// Persist only the live AA settings changed by BAR0's VIDEO rows. Like
/// `persist_renderer_mode`, this avoids rewriting unrelated enhancement keys
/// from a mission session that does not own their interactive frontend state.
pub(crate) fn persist_gpu_antialiasing_settings(
    msaa: GpuMsaaMode,
    fxaa: bool,
) -> io::Result<()> {
    write_config_edits(&[
        ("video", GPU_MSAA_KEY, msaa.as_config_value()),
        ("video", GPU_FXAA_KEY, bool_text(fxaa).as_str()),
    ])
}

/// Persist only the live render-distance levels changed by BAR0's VIDEO
/// rows. Like `persist_renderer_mode`, this avoids rewriting unrelated
/// gameplay enhancement keys from a mission session that does not own their
/// interactive frontend state.
pub(crate) fn persist_render_distance_levels(
    terrain_level: u8,
    object_level: u8,
) -> io::Result<()> {
    let terrain = terrain_level.to_string();
    let object = object_level.to_string();
    write_config_edits(&[
        ("video", TERRAIN_DISTANCE_KEY, terrain.as_str()),
        ("video", OBJECT_DISTANCE_KEY, object.as_str()),
    ])
}

/// `[video] show_fps` - the Options → Video "Show FPS" row. OFF by
/// default; mission setup ORs it with the `--fps`/`--show-fps` command-line
/// flag, which remains an override that forces the readout on.
pub(crate) const SHOW_FPS_KEY: &str = "show_fps";

/// Persist the Show FPS preference through the shared transform.
pub(crate) fn persist_show_fps(enabled: bool) -> io::Result<()> {
    write_config_edits(&[("video", SHOW_FPS_KEY, bool_text(enabled).as_str())])
}

// ---- [controls] device bindings and tuning -------------------------------
//
// The keybind editor's analog axis rows and the Options → Controls pad rows
// share this writer. Everything menu-editable is written explicitly in one
// pass so menu rebinding cannot silently drop rows; `device` is deliberately
// absent - it is a probe-workflow key the read-modify-write transform
// preserves untouched.

/// Shortest round-trip percent serialization: the f32 percent value prints
/// without trailing-zero noise and parses back bit-exactly (`6.25` for the
/// oracle deadzone, `200` for the default sensitivity).
pub(crate) fn percent_text(fraction: f32) -> String {
    let percent = fraction * 100.0;
    if percent == percent.round() && percent.abs() < 1e6 {
        format!("{}", percent.round() as i32)
    } else {
        format!("{percent}")
    }
}

/// `(section, key, value)` edits `persist_gamepad_settings` applies -
/// exposed for tests so the transform is verifiable without file IO.
pub(crate) fn gamepad_edits(settings: &crate::input::GamepadSettings) -> Vec<(String, String, String)> {
    let axis_text = |binding: crate::input::PadAxisBinding| {
        let text = binding.binding_text();
        if text.is_empty() {
            "none".to_string()
        } else {
            text
        }
    };
    let mut owned: Vec<(String, String, String)> = Vec::new();
    let mut push = |key: &str, value: String| {
        owned.push(("controls".to_string(), key.to_string(), value));
    };
    push("deadzone_percent", percent_text(settings.deadzone));
    push("sensitivity_percent", percent_text(settings.sensitivity));
    push("pitch_sensitivity_percent", percent_text(settings.pitch_sensitivity));
    push("roll_sensitivity_percent", percent_text(settings.roll_sensitivity));
    push("yaw_sensitivity_percent", percent_text(settings.yaw_sensitivity));
    push(
        "pad_invert_pitch",
        settings.invert_pitch.config_value().to_string(),
    );
    push(
        "pad_invert_roll",
        settings.invert_roll.config_value().to_string(),
    );
    push(
        "pad_invert_yaw",
        settings.invert_yaw.config_value().to_string(),
    );
    push("invert_collective", bool_text(settings.invert_collective));
    push("cyclic_pitch_axis", axis_text(settings.pitch_axis));
    push("cyclic_roll_axis", axis_text(settings.roll_axis));
    push("pedals_axis", axis_text(settings.yaw_axis));
    push("collective_axis", axis_text(settings.collective_axis));
    push(
        "collective_endpoint_margin_percent",
        percent_text(settings.collective_endpoint_margin),
    );
    push("collective_rate", settings.collective_rate.to_string());
    push("menu_axis", axis_text(settings.menu_axis));
    owned
}

/// Persist the complete menu-editable `[controls]` configuration through the
/// shared read-modify-write transform.
pub(crate) fn persist_gamepad_settings(settings: &crate::input::GamepadSettings) -> io::Result<()> {
    let owned = gamepad_edits(settings);
    let edits: Vec<(&str, &str, &str)> = owned
        .iter()
        .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
        .collect();
    write_config_edits(&edits)
}

pub(crate) fn persist_gamepad_device(device: Option<&str>) -> io::Result<()> {
    write_config_edits(&[("controls", "device", device.unwrap_or("auto"))])
}

pub(crate) fn persist_soundbank(path: Option<&str>) -> io::Result<()> {
    write_config_edits(&[("sound-music", "soundfont", path.unwrap_or("auto"))])
}

pub(crate) fn persist_view_cycle(cycle: &[u8]) -> io::Result<()> {
    let value = if cycle.is_empty() {
        "none".to_string()
    } else {
        cycle
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",")
    };
    write_config_edits(&[("camera", "view_cycle", &value)])
}

pub(crate) fn persist_zoom_presets(presets: &[u32]) -> io::Result<()> {
    let value = presets
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    write_config_edits(&[("zoom", "zoom_presets", &value)])
}

pub(crate) fn persist_map_free_pan(enabled: bool) -> io::Result<()> {
    write_config_edits(&[("menu", "map_free_pan", bool_text(enabled).as_str())])
}

pub(crate) fn persist_invert_reverse_steering(enabled: bool) -> io::Result<()> {
    write_config_edits(&[(
        "vehicle",
        "invert_reverse_steering",
        bool_text(enabled).as_str(),
    )])
}

// ---- [net] multiplayer defaults -----------------------------------------
//
// `server` seeds the Rust-server join wizard's address field. It is
// rewritten whenever a server address is used successfully (lobby fetch or
// lobby join), so the last reachable host becomes the next session's
// default without any menu work.

pub(crate) const MP_SERVER_KEY: &str = "server";

/// Fallback when `[net] server` is absent or blank.
pub(crate) const MP_SERVER_DEFAULT: &str = "127.0.0.1:7777";

/// Read `[net] server` from a parsed config document.
pub(crate) fn mp_default_server(config: Option<&Config>) -> String {
    config
        .and_then(|config| config.get("net", MP_SERVER_KEY))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(MP_SERVER_DEFAULT)
        .to_string()
}

/// Persist a successfully-used server address as the `[net] server`
/// default. Blank input is ignored rather than erasing the last good host.
pub(crate) fn persist_mp_server(addr: &str) -> io::Result<()> {
    let addr = addr.trim();
    if addr.is_empty() {
        return Ok(());
    }
    write_config_edits(&[("net", MP_SERVER_KEY, addr)])
}

// ---- [gameplay-tuning] gameplay profiles --------------------------------
//
// Optional per-group gameplay tuning (cg_core::sim::GameplayTuning). The
// single-player Options menu edits these keys; multiplayer lobbies never
// read or write them - the server-authoritative START modifiers are the
// only tuning source in a networked match, and leaving a lobby restores
// whatever local values were here before joining.
//
// Key scheme under `[gameplay-tuning]`: `<side>_health`, `<side>_range`,
// `<side>_ammo` hold bounded percentages (health/range 25..=400 step 25,
// ammo 0..=400 step 25; 100 = stock), and `<side>_weapons` holds a
// comma-separated list of disabled weapon tokens (`cannon`, `rockets`,
// `stingers`, `hellfires`, `sidewinders`, `artillery`, `ground_missiles`).
// Missing keys/section resolve to stock. The pre-reorganization `[tuning]`
// section remains a read-only migration source.

use cg_core::sim::{weapon_toggle, GameplayTuning, GroupTuning, TuningSide};

/// Canonical Gameplay Tuning config section, matching the Options menu page.
pub(crate) const GAMEPLAY_TUNING_SECTION: &str = "gameplay-tuning";

const TUNING_FIELDS: [&str; 4] = ["health", "range", "ammo", "weapons"];

fn tuning_key(side: TuningSide, field: &str) -> String {
    format!("{}_{}", side.name(), field)
}

/// Read a tuning key from canonical `[gameplay-tuning]` first, falling back
/// to legacy `[tuning]`.
fn tuning_value<'a>(config: &'a Config, key: &str) -> Option<&'a str> {
    config
        .get(GAMEPLAY_TUNING_SECTION, key)
        .or_else(|| config.get("tuning", key))
}

fn tuning_u16(config: &Config, side: TuningSide, field: &str, stock: u16) -> u16 {
    tuning_value(config, &tuning_key(side, field))
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(stock)
}

fn tuning_group_from_config(config: Option<&Config>, side: TuningSide) -> GroupTuning {
    let Some(config) = config else {
        return GroupTuning::stock();
    };
    let mut group = GroupTuning {
        health_percent: tuning_u16(config, side, "health", 100),
        range_percent: tuning_u16(config, side, "range", 100),
        ammo_percent: tuning_u16(config, side, "ammo", 100),
        disabled_weapons: 0,
    };
    if let Some(list) = tuning_value(config, &tuning_key(side, "weapons")) {
        for token in list.split(',') {
            if let Some(bit) = weapon_toggle::bit_for_name(token) {
                group.disabled_weapons |= bit;
            }
        }
    }
    // Out-of-range or off-grid values fall back to stock rather than
    // propagating an invalid profile into the sim.
    if !group.is_valid() {
        return GroupTuning::stock();
    }
    group
}

/// Read the `[gameplay-tuning]` section into a [`GameplayTuning`]. Absent
/// or invalid fields resolve to stock per group.
pub(crate) fn tuning_from_config(config: Option<&Config>) -> GameplayTuning {
    let enemy_count_percent = config
        .and_then(|config| tuning_value(config, "enemy_count"))
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(100);
    let tuning = GameplayTuning {
        player: tuning_group_from_config(config, TuningSide::Player),
        allies: tuning_group_from_config(config, TuningSide::Allies),
        enemies: tuning_group_from_config(config, TuningSide::Enemies),
        enemy_count_percent,
    };
    if tuning.is_valid() {
        tuning
    } else {
        GameplayTuning {
            enemy_count_percent: 100,
            ..tuning
        }
    }
}

/// `(section, key, value)` edits `persist_tuning` applies - exposed for
/// tests so the transform is verifiable without file IO.
pub(crate) fn tuning_edits(tuning: &GameplayTuning) -> Vec<(String, String, String)> {
    let mut owned = Vec::new();
    owned.push((
        GAMEPLAY_TUNING_SECTION.to_string(),
        "enemy_count".to_string(),
        tuning.enemy_count_percent.to_string(),
    ));
    for side in TuningSide::ALL {
        let group = *tuning.group(side);
        for field in TUNING_FIELDS {
            let value = match field {
                "health" => group.health_percent.to_string(),
                "range" => group.range_percent.to_string(),
                "ammo" => group.ammo_percent.to_string(),
                _ => weapon_toggle::NAMES
                    .iter()
                    .filter(|(bit, _)| group.weapon_disabled(*bit))
                    .map(|(_, name)| *name)
                    .collect::<Vec<_>>()
                    .join(","),
            };
            owned.push((
                GAMEPLAY_TUNING_SECTION.to_string(),
                tuning_key(side, field),
                value,
            ));
        }
    }
    owned
}

/// Persist the full tuning profile through the shared read-modify-write
/// transform. Only single-player callers may invoke this - multiplayer
/// tuning lives exclusively in the server lobby.
pub(crate) fn persist_tuning(tuning: &GameplayTuning) -> io::Result<()> {
    let owned = tuning_edits(tuning);
    let edits: Vec<(&str, &str, &str)> = owned
        .iter()
        .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
        .collect();
    write_config_edits(&edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let unique = format!(
                "comanche-config-test-{label}-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(unique);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_tree(label: &str) -> (TestDir, ProcessPaths) {
        let root = TestDir::new(label);
        let paths = ProcessPaths {
            working_dir: root.path().join("cwd"),
            executable_dir: root.path().join("exe"),
        };
        std::fs::create_dir_all(&paths.working_dir).unwrap();
        std::fs::create_dir_all(&paths.executable_dir).unwrap();
        (root, paths)
    }

    fn write_config(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
    }

    fn resolve_for_test(args: &[String], paths: &ProcessPaths) -> ConfigLocation {
        resolve_config_location_from(args, paths, |path| path.is_file())
    }

    #[test]
    fn explicit_config_override_wins_over_working_and_executable_copies() {
        let (_root, paths) = test_tree("explicit");
        let explicit_dir = paths.working_dir.join("custom");
        std::fs::create_dir_all(&explicit_dir).unwrap();
        let explicit = explicit_dir.join("client.cfg");
        write_config(&explicit, "[video]\nresolution = 640x480\n");
        write_config(&paths.working_dir.join(CONFIG_FILENAME), "[video]\n");
        write_config(&paths.executable_dir.join(CONFIG_FILENAME), "[video]\n");

        let explicit_text = explicit.to_string_lossy().into_owned();
        let args = vec![
            "comanche".to_string(),
            "mission".to_string(),
            "--config".to_string(),
            explicit_text,
        ];
        let location = resolve_for_test(&args, &paths);
        assert_eq!(location.path, explicit);
        assert_eq!(location.base_dir, explicit_dir);
        assert!(location.exists);
    }

    #[test]
    fn relative_explicit_config_is_anchored_to_the_working_directory() {
        let (_root, paths) = test_tree("explicit-relative");
        let explicit = paths.working_dir.join("custom.cfg");
        write_config(&explicit, "[video]\n");

        let args = vec![
            "comanche".to_string(),
            "--config".to_string(),
            "custom.cfg".to_string(),
        ];
        let location = resolve_for_test(&args, &paths);
        assert_eq!(location.path, explicit);
        assert_eq!(location.base_dir, paths.working_dir);
        assert!(location.exists);
    }

    #[test]
    fn explicit_config_override_is_the_write_target_even_when_missing() {
        let (_root, paths) = test_tree("explicit-missing");
        write_config(&paths.executable_dir.join(CONFIG_FILENAME), "[video]\n");
        let explicit = paths.working_dir.join("new-client.cfg");
        let args = vec![
            "comanche".to_string(),
            format!("--config={}", explicit.to_string_lossy()),
        ];
        let location = resolve_for_test(&args, &paths);
        assert_eq!(location.path, explicit);
        assert_eq!(location.base_dir, paths.working_dir);
        assert!(!location.exists);
    }

    #[test]
    fn executable_config_wins_before_working_directory_config() {
        let (_root, paths) = test_tree("cwd");
        write_config(&paths.working_dir.join(CONFIG_FILENAME), "[video]\n");
        write_config(&paths.executable_dir.join(CONFIG_FILENAME), "[video]\n");

        let location = resolve_for_test(&["comanche".to_string()], &paths);
        assert_eq!(location.path, paths.executable_dir.join(CONFIG_FILENAME));
        assert_eq!(location.base_dir, paths.executable_dir);
        assert!(location.exists);
    }

    #[test]
    fn executable_config_is_used_when_no_working_copy_exists() {
        let (_root, paths) = test_tree("exe");
        write_config(&paths.executable_dir.join(CONFIG_FILENAME), "[video]\n");

        let location = resolve_for_test(&["comanche".to_string()], &paths);
        assert_eq!(location.path, paths.executable_dir.join(CONFIG_FILENAME));
        assert_eq!(location.base_dir, paths.executable_dir);
        assert!(location.exists);
    }

    #[test]
    fn working_directory_config_is_used_when_no_executable_copy_exists() {
        let (_root, paths) = test_tree("cwd-only");
        write_config(&paths.working_dir.join(CONFIG_FILENAME), "[video]\n");

        let location = resolve_for_test(&["comanche".to_string()], &paths);
        assert_eq!(location.path, paths.working_dir.join(CONFIG_FILENAME));
        assert_eq!(location.base_dir, paths.working_dir);
        assert!(location.exists);
    }

    #[test]
    fn absent_config_selects_working_write_target_and_executable_base() {
        let (_root, paths) = test_tree("absent");
        let location = resolve_for_test(&["comanche".to_string()], &paths);
        assert_eq!(location.path, paths.working_dir.join(CONFIG_FILENAME));
        assert_eq!(location.base_dir, paths.executable_dir);
        assert!(!location.exists);
    }

    #[test]
    fn absent_config_in_a_portable_install_selects_the_executable_write_target() {
        let (_root, paths) = test_tree("absent-portable");
        std::fs::write(paths.executable_dir.join("Cgold.pff"), b"portable").unwrap();
        let location = resolve_for_test(&["comanche".to_string()], &paths);
        assert_eq!(location.path, paths.executable_dir.join(CONFIG_FILENAME));
        assert_eq!(location.base_dir, paths.executable_dir);
        assert!(!location.exists);
    }

    #[test]
    fn resource_archive_also_marks_a_portable_install() {
        let (_root, paths) = test_tree("resource-portable");
        std::fs::write(paths.executable_dir.join("Resource.pff"), b"portable").unwrap();
        let location = resolve_for_test(&["comanche".to_string()], &paths);
        assert_eq!(location.path, paths.executable_dir.join(CONFIG_FILENAME));
        assert!(!location.exists);
    }

    #[test]
    fn config_relative_paths_join_the_config_directory_and_absolute_paths_stay_absolute() {
        let base = Path::new("install-config-dir");
        assert_eq!(
            resolve_config_relative_path(base, "assets"),
            base.join("assets")
        );
        let absolute = std::env::temp_dir().join("comanche-absolute-assets");
        let absolute_text = absolute.to_string_lossy().into_owned();
        assert_eq!(
            resolve_config_relative_path(base, &absolute_text),
            absolute
        );
    }

    #[test]
    fn config_flag_is_removed_without_shifting_positional_arguments() {
        let args = vec![
            "comanche".to_string(),
            "--config".to_string(),
            "client.cfg".to_string(),
            "mission".to_string(),
            "C1M1".to_string(),
        ];
        assert_eq!(
            args_without_config_override(&args),
            vec![
                "comanche".to_string(),
                "mission".to_string(),
                "C1M1".to_string()
            ]
        );

        let inline = vec![
            "comanche".to_string(),
            "mission".to_string(),
            "--config=client.cfg".to_string(),
            "C1M1".to_string(),
        ];
        assert_eq!(
            args_without_config_override(&inline),
            vec![
                "comanche".to_string(),
                "mission".to_string(),
                "C1M1".to_string()
            ]
        );
    }

    #[test]
    fn portable_example_documents_every_bindable_action_with_oracle_defaults() {
        let example_text = include_str!("../../../comanche.cfg.example");
        let example = Config::parse(example_text);
        for spec in config::KEYBIND_SPECS {
            assert_eq!(
                example.get(spec.section, spec.action),
                Some(spec.default),
                "example config entry {}::{} must match the compiled retail default",
                spec.section,
                spec.action
            );
        }
        assert_eq!(example.get("net", MP_SERVER_KEY), Some(MP_SERVER_DEFAULT));
        assert_eq!(example.get("assets", "dir"), Some("."));
    }

    #[test]
    fn writes_update_the_selected_config_and_create_the_missing_target() {
        let (_root, paths) = test_tree("writes");
        let working = paths.working_dir.join(CONFIG_FILENAME);
        let executable = paths.executable_dir.join(CONFIG_FILENAME);
        write_config(&working, "[video]\nresolution = 640x480\n");
        write_config(&executable, "[video]\nresolution = 320x200\n");

        let selected = resolve_for_test(&["comanche".to_string()], &paths);
        write_config_edits_to(&selected.path, &[("video", "resolution", "800x600")]).unwrap();
        assert!(std::fs::read_to_string(&working)
            .unwrap()
            .contains("resolution = 640x480"));
        assert!(std::fs::read_to_string(&executable)
            .unwrap()
            .contains("resolution = 800x600"));

        let (_empty_root, empty_paths) = test_tree("writes-empty");
        let target = resolve_for_test(&["comanche".to_string()], &empty_paths).path;
        write_config_edits_to(&target, &[("video", "show_fps", "true")]).unwrap();
        assert_eq!(target, empty_paths.working_dir.join(CONFIG_FILENAME));
        assert!(std::fs::read_to_string(&target)
            .unwrap()
            .contains("show_fps = true"));
    }

    #[test]
    fn control_persistence_serializes_every_bindable_action() {
        let keybinds = Keybinds::defaults();
        let tuning = FlightTuning::oracle();
        let mut owned = Vec::new();
        for spec in config::KEYBIND_SPECS {
            owned.push((
                spec.section,
                spec.action,
                keybinds.binding_text(spec.action),
            ));
        }
        assert_eq!(owned.len(), config::KEYBIND_SPECS.len());
        assert!(owned.iter().all(|(_, _, value)| !value.is_empty()));
        assert_eq!(tuning.flight_model, FlightModel::Easy);
    }

    #[test]
    fn enhancement_settings_use_shipping_defaults_and_round_trip_through_text() {
        assert_eq!(
            EnhancementSettings::from_config(None),
            EnhancementSettings::stock()
        );
        assert_eq!(EnhancementSettings::stock().renderer_mode, RendererMode::Gpu);
        let config = Config::parse(
            "[enhancements]\nenhanced_rockets = true\nenhanced_cannon = true\nenhanced_hellfires = true\nrenderer = gpu\ngpu_anti_aliasing = true\n",
        );
        let settings = EnhancementSettings::from_config(Some(&config));
        assert!(settings.enhanced_rockets);
        assert!(settings.enhanced_cannon);
        assert!(settings.enhanced_hellfires);
        assert_eq!(settings.renderer_mode, RendererMode::Gpu);
        let gpu_off = Config::parse("[enhancements]\ngpu_renderer = false\n");
        assert_eq!(
            EnhancementSettings::from_config(Some(&gpu_off)).renderer_mode,
            RendererMode::CpuOriginal,
            "legacy explicit false remains an oracle-CPU opt-in"
        );
        let enhanced_cpu = Config::parse("[enhancements]\nrenderer = cpu-enhanced\n");
        assert_eq!(
            EnhancementSettings::from_config(Some(&enhanced_cpu)).renderer_mode,
            RendererMode::CpuEnhanced
        );
        let explicit_renderer_wins = Config::parse(
            "[enhancements]\ngpu_renderer = false\nrenderer = gpu\n",
        );
        assert_eq!(
            EnhancementSettings::from_config(Some(&explicit_renderer_wins)).renderer_mode,
            RendererMode::Gpu
        );
        assert_eq!(settings.gpu_msaa, GpuMsaaMode::X4);
        assert!(!settings.gpu_fxaa);
        assert_eq!(settings.terrain_distance_level, 0);
        assert_eq!(settings.object_distance_level, 0);
        // Legacy boolean spellings still parse: true maps to the original
        // on/off preset's 2x level, false to stock.
        let legacy = Config::parse("[enhancements]\nenhanced_render_distance = true\n");
        let migrated = EnhancementSettings::from_config(Some(&legacy));
        assert_eq!(
            migrated.terrain_distance_level,
            crate::mission_objects::RENDER_DISTANCE_LEGACY_TRUE_LEVEL
        );
        assert_eq!(
            migrated.object_distance_level,
            crate::mission_objects::RENDER_DISTANCE_LEGACY_TRUE_LEVEL
        );
        let int_config = Config::parse("[enhancements]\nenhanced_render_distance = 4\n");
        let migrated = EnhancementSettings::from_config(Some(&int_config));
        assert_eq!(migrated.terrain_distance_level, 4);
        assert_eq!(migrated.object_distance_level, 4);
        let max_config = Config::parse("[enhancements]\nterrain_distance = 9\nobject_distance = 99\n");
        let migrated = EnhancementSettings::from_config(Some(&max_config));
        assert_eq!(migrated.terrain_distance_level, 9);
        assert_eq!(migrated.object_distance_level, 9);
        // Existing level-6 configurations retain their original 5x meaning;
        // the added high-end options occupy levels 7, 8, and 9.
        let level6_config = Config::parse("[enhancements]\nobject_distance = 6\n");
        assert_eq!(
            EnhancementSettings::from_config(Some(&level6_config)).object_distance_level,
            6
        );

        // The explicit MSAA key wins over the legacy boolean migration source;
        // FXAA is independent and defaults off.
        let aa_config = Config::parse(
            "[enhancements]\ngpu_anti_aliasing = true\ngpu_msaa = 2x\ngpu_fxaa = true\n",
        );
        let aa_settings = EnhancementSettings::from_config(Some(&aa_config));
        assert_eq!(aa_settings.gpu_msaa, GpuMsaaMode::X2);
        assert!(aa_settings.gpu_fxaa);

        // The roster-aircraft permission is also defaulted on: absent key
        // means allowed, explicit false restores the stock single-aircraft
        // campaign, and persistence round-trips.
        assert!(settings.allow_aircraft_selection);
        let aircraft_off = Config::parse("[enhancements]\nallow_aircraft_selection = false\n");
        assert!(!EnhancementSettings::from_config(Some(&aircraft_off)).allow_aircraft_selection);
        // Legacy migration: a config carrying only the pre-rename
        // `advanced_cannon` key still honors the toggle; the new key wins
        // when both are present.
        let legacy_cannon = Config::parse("[enhancements]\nadvanced_cannon = true\n");
        assert!(enhanced_cannon_from_config(&legacy_cannon));
        let both = Config::parse("[enhancements]\nadvanced_cannon = true\nenhanced_cannon = false\n");
        assert!(!enhanced_cannon_from_config(&both));

        let edits = enhancement_edits(&settings);
        let edit_refs: Vec<(&str, &str, &str)> = edits
            .iter()
            .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
            .collect();
        let updated = config::update_text("[video]\nresolution = 640x480\n", &edit_refs);
        let reparsed = Config::parse(&updated);
        assert_eq!(EnhancementSettings::from_config(Some(&reparsed)), settings);
        // The transform creates the section when absent and edits in place
        // when present, preserving unrelated lines.
        assert!(updated.contains("resolution = 640x480"));
        assert!(updated.contains("[enhancements]"));
    }

    #[test]
    fn rocket_burst_mode_parses_cycles_and_round_trips() {
        // Absent key and stock value both resolve to the pass-through mode.
        assert_eq!(
            EnhancementSettings::stock().rocket_burst_mode,
            RocketBurstMode::Single
        );
        for (text, mode) in [
            ("1x", RocketBurstMode::Single),
            ("2x", RocketBurstMode::Pair),
            ("4X", RocketBurstMode::Quad),
            ("8x", RocketBurstMode::Octet),
            ("auto", RocketBurstMode::Auto),
        ] {
            let config = Config::parse(&format!("[enhancements]\nrocket_burst_mode = {text}\n"));
            assert_eq!(
                EnhancementSettings::from_config(Some(&config)).rocket_burst_mode,
                mode,
                "config value {text}"
            );
        }
        // Unknown or malformed values fall back to stock rather than failing.
        let bogus = Config::parse("[enhancements]\nrocket_burst_mode = everything\n");
        assert_eq!(
            EnhancementSettings::from_config(Some(&bogus)).rocket_burst_mode,
            RocketBurstMode::Single
        );
        // The cycle order is the menu/keybind order and wraps both ways.
        assert_eq!(RocketBurstMode::Single.cycle(true), RocketBurstMode::Pair);
        assert_eq!(RocketBurstMode::Octet.cycle(true), RocketBurstMode::Auto);
        assert_eq!(RocketBurstMode::Auto.cycle(true), RocketBurstMode::Single);
        assert_eq!(RocketBurstMode::Single.cycle(false), RocketBurstMode::Auto);
        // Persistence round-trips a non-stock mode through the text transform.
        let mut settings = EnhancementSettings::stock();
        settings.rocket_burst_mode = RocketBurstMode::Octet;
        let edits = enhancement_edits(&settings);
        let edit_refs: Vec<(&str, &str, &str)> = edits
            .iter()
            .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
            .collect();
        let updated = config::update_text("", &edit_refs);
        assert_eq!(
            EnhancementSettings::from_config(Some(&Config::parse(&updated))).rocket_burst_mode,
            RocketBurstMode::Octet
        );
        // Burst counts match the preset labels; single/auto have none.
        assert_eq!(RocketBurstMode::Pair.burst_count(), Some(2));
        assert_eq!(RocketBurstMode::Quad.burst_count(), Some(4));
        assert_eq!(RocketBurstMode::Octet.burst_count(), Some(8));
        assert_eq!(RocketBurstMode::Single.burst_count(), None);
        assert_eq!(RocketBurstMode::Auto.burst_count(), None);
    }

    #[test]
    fn gamepad_edits_round_trip_through_the_text_transform() {
        use crate::input::{GamepadSettings, PadAxis, PadAxisBinding};
        let mut settings = GamepadSettings::default();
        let mut collective = PadAxisBinding::unbound();
        collective.push_axis(PadAxis::RightY);
        collective.push_axis(PadAxis::Raw(3));
        settings.collective_axis = collective;
        settings.invert_collective = true;
        settings.collective_rate = 12;
        let edits = gamepad_edits(&settings);
        let edit_refs: Vec<(&str, &str, &str)> = edits
            .iter()
            .map(|(section, key, value)| (section.as_str(), key.as_str(), value.as_str()))
            .collect();
        let updated = config::update_text(
            "[controls]\n# probe comment\ndevice = Extreme 3D\n[video]\nresolution = 640x480\n",
            &edit_refs,
        );
        // Unwritten probe-workflow keys and unrelated lines survive the pass.
        assert!(updated.contains("device = Extreme 3D"));
        assert!(updated.contains("resolution = 640x480"));
        assert!(updated.contains("collective_axis = gamepad:right_y,sdl:a3"));
        assert!(updated.contains("collective_rate = 12"));
        let reparsed = Config::parse(&updated);
        let reloaded = GamepadSettings::from_config(Some(&reparsed));
        assert_eq!(reloaded.collective_axis, collective);
        assert!(reloaded.invert_collective);
        assert_eq!(reloaded.collective_rate, 12);
        // The oracle deadzone ratio serializes exactly: 6.25 percent, no
        // trailing-zero or float noise.
        assert!(updated.contains("deadzone_percent = 6.25"));
        assert!(updated.contains("sensitivity_percent = 200"));
        assert!((reloaded.deadzone - 0.0625).abs() < f32::EPSILON);
        // Unbound axes serialize as `none` rather than an empty value.
        let mut unbound_stock = GamepadSettings::default();
        unbound_stock.pitch_axis = PadAxisBinding::unbound();
        unbound_stock.roll_axis = PadAxisBinding::unbound();
        unbound_stock.yaw_axis = PadAxisBinding::unbound();
        unbound_stock.collective_axis = PadAxisBinding::unbound();
        unbound_stock.menu_axis = PadAxisBinding::unbound();
        let stock = gamepad_edits(&unbound_stock);
        let axis_values: Vec<&str> = stock
            .iter()
            .filter(|(_, key, _)| key.ends_with("_axis"))
            .map(|(_, _, value)| value.as_str())
            .collect();
        assert_eq!(axis_values.len(), 5);
        assert!(axis_values.iter().all(|value| *value == "none"));
        // The compiled defaults serialize the standard pad layout.
        let defaults = gamepad_edits(&GamepadSettings::default());
        let default_axis = |key: &str| {
            defaults
                .iter()
                .find(|(_, candidate, _)| candidate == key)
                .map(|(_, _, value)| value.as_str())
                .expect("axis edit present")
        };
        assert_eq!(default_axis("cyclic_pitch_axis"), "gamepad:left_y");
        assert_eq!(default_axis("cyclic_roll_axis"), "gamepad:left_x");
        assert_eq!(default_axis("pedals_axis"), "gamepad:right_x");
        assert_eq!(default_axis("collective_axis"), "gamepad:right_y");
        assert_eq!(default_axis("menu_axis"), "gamepad:left_y");
    }

    #[test]
    fn msaa_cycling_skips_unsupported_modes_and_starts_from_the_displayed_fallback() {
        assert_eq!(GpuMsaaMode::Off.cycle(true, true, true), GpuMsaaMode::X2);
        assert_eq!(GpuMsaaMode::X2.cycle(true, true, true), GpuMsaaMode::X4);
        assert_eq!(GpuMsaaMode::X4.cycle(true, true, true), GpuMsaaMode::Off);
        assert_eq!(GpuMsaaMode::Off.cycle(true, false, true), GpuMsaaMode::X4);
        assert_eq!(GpuMsaaMode::Off.cycle(true, true, false), GpuMsaaMode::X2);
        // A hand-edited 4x selection displays as its 2x fallback on an
        // adapter without 4x. Cycling starts from that displayed mode rather
        // than consuming one invisible press merely to rewrite the config.
        assert_eq!(GpuMsaaMode::X4.cycle(true, true, false), GpuMsaaMode::Off);
        assert_eq!(GpuMsaaMode::X4.cycle(false, true, false), GpuMsaaMode::Off);
        assert_eq!(GpuMsaaMode::X2.cycle(true, false, false), GpuMsaaMode::Off);
    }

    #[test]
    fn mp_default_server_reads_net_section_with_fallbacks() {
        assert_eq!(mp_default_server(None), MP_SERVER_DEFAULT);
        assert_eq!(
            mp_default_server(Some(&Config::parse("[video]\nresolution = 1x1\n"))),
            MP_SERVER_DEFAULT
        );
        assert_eq!(
            mp_default_server(Some(&Config::parse("[net]\nserver = example.com\n"))),
            "example.com"
        );
        assert_eq!(
            mp_default_server(Some(&Config::parse("[net]\nserver =   \n"))),
            MP_SERVER_DEFAULT
        );
    }

    /// Split-channel migration: each new key wins for its own channel once
    /// explicitly set - including an explicit 0 - while the absent channel
    /// keeps the legacy slider's level.
    #[test]
    fn split_distance_keys_migrate_per_channel_from_legacy_level() {
        // Legacy-only config seeds BOTH channels (the pre-split slider).
        let legacy_only = Config::parse("[enhancements]\nenhanced_render_distance = 4\n");
        let settings = EnhancementSettings::from_config(Some(&legacy_only));
        assert_eq!(settings.terrain_distance_level, 4);
        assert_eq!(settings.object_distance_level, 4);

        // Terrain explicitly OFF while objects keep the migrated level 4.
        let terrain_off =
            Config::parse("[enhancements]\nenhanced_render_distance = 4\nterrain_distance = 0\n");
        let settings = EnhancementSettings::from_config(Some(&terrain_off));
        assert_eq!(settings.terrain_distance_level, 0);
        assert_eq!(settings.object_distance_level, 4);

        // Object channel set without legacy: terrain stays stock.
        let object_only = Config::parse("[enhancements]\nobject_distance = 2\n");
        let settings = EnhancementSettings::from_config(Some(&object_only));
        assert_eq!(settings.terrain_distance_level, 0);
        assert_eq!(settings.object_distance_level, 2);

        // An explicit 0 on one channel does not resurrect the legacy level,
        // and persistence never rewrites the legacy key itself.
        let settings = EnhancementSettings {
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            terrain_distance_level: 0,
            object_distance_level: 4,
            renderer_mode: RendererMode::CpuOriginal,
            gpu_msaa: GpuMsaaMode::Off,
            gpu_fxaa: false,
            allow_aircraft_selection: true,
            rocket_burst_mode: RocketBurstMode::Single,
        };
        let edits = enhancement_edits(&settings);
        assert!(edits
            .iter()
            .all(|(_, key, _)| key != ENHANCED_RENDER_DISTANCE_KEY));
        assert!(edits
            .iter()
            .any(|(_, key, value)| { key == TERRAIN_DISTANCE_KEY && value == "0" }));
        assert!(edits
            .iter()
            .any(|(_, key, value)| { key == OBJECT_DISTANCE_KEY && value == "4" }));
    }
}
