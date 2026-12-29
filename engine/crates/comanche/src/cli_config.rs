use std::path::{Path, PathBuf};

/// Process arguments with the global config selector removed. This keeps a
/// config path that happens to look like another flag from being interpreted
/// as that flag.
fn cli_args() -> Vec<String> {
    let raw: Vec<String> = std::env::args().collect();
    crate::config_store::args_without_config_override(&raw)
}

/// Parse `--flight-model easy|advanced` (or `--flight-model=easy`) from
/// the process arguments. Accepts both forms because the existing
/// subcommand argument parsing is positional and the flag can appear
/// after any subcommand, e.g. `comanche mission C1M1 --flight-model easy`.
pub(crate) fn cli_flight_model() -> Option<cg_core::FlightModel> {
    let args: Vec<String> = cli_args();
    for (index, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix("--flight-model=") {
            if let Some(model) = cg_core::FlightModel::parse(value) {
                return Some(model);
            }
            eprintln!("warning: unknown --flight-model value {value:?} - expected easy|advanced");
        } else if arg == "--flight-model" {
            match args
                .get(index + 1)
                .and_then(|v| cg_core::FlightModel::parse(v))
            {
                Some(model) => return Some(model),
                None => eprintln!("warning: --flight-model expects easy|advanced"),
            }
        }
    }
    None
}

/// Interactive world-renderer backend selected by the Video options.
/// CPU is the default everywhere; the GPU path is an experimental
/// presentation-only prototype and never changes simulation state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RendererMode {
    Cpu,
    Gpu,
}

/// Forward-cockpit artwork/layout family. `Comanche` is the canonical retail
/// panel; the others are original procedural panels keyed to the selected
/// helicopter, each a bespoke composition iterated against reference
/// photography.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CockpitStyle {
    Comanche,
    Apache,
    Havoc,
    Hind,
    Tiger,
    Rooivalk,
    Scobra,
    Werewolf,
    Gazelle,
    Blackhawk,
    Mi8,
}

impl CockpitStyle {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "comanche" | "stock" | "default" => Some(Self::Comanche),
            "apache" | "attack" => Some(Self::Apache),
            "havoc" | "mi28" | "mi-28" => Some(Self::Havoc),
            "hind" | "mi24" | "mi-24" => Some(Self::Hind),
            "tiger" | "tigre" | "ec665" => Some(Self::Tiger),
            "rooivalk" => Some(Self::Rooivalk),
            "scobra" | "cobra" | "ah1" | "ah-1" => Some(Self::Scobra),
            "werewolf" | "ka50" | "ka-50" | "hokum" => Some(Self::Werewolf),
            "gazelle" | "sa342" => Some(Self::Gazelle),
            "blackhawk" | "mh60" | "mh-60" | "mh60blck" | "black hawk" => Some(Self::Blackhawk),
            "mi8" | "mi-8" | "hip" => Some(Self::Mi8),
            _ => None,
        }
    }
}

/// Resolve the cockpit style from the aircraft actually being flown: the
/// cockpit is a property of the airframe, not an independent user setting.
/// `--cockpit <family>` remains as a per-run development override for
/// cockpit artwork iteration. Airframes without a bespoke panel (buff,
/// xtrm) keep the canonical retail cockpit.
pub(crate) fn configured_cockpit_style(vehicle: &cg_core::VehicleProfile) -> CockpitStyle {
    if let Some(value) = flag_value("--cockpit").or_else(|| flag_value("--cockpit-style")) {
        if let Some(style) = CockpitStyle::parse(&value) {
            return style;
        }
        eprintln!("warning: unknown --cockpit value {value:?} - expected an aircraft family name");
        return CockpitStyle::Comanche;
    }
    let stem = vehicle
        .model_asset
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    CockpitStyle::parse(&stem).unwrap_or(CockpitStyle::Comanche)
}

/// Seat lateral offset for presentation. Normally the flown vehicle's own;
/// an explicit `--cockpit` override means the user is previewing another
/// airframe's cockpit (often over a replay recorded with the Comanche), so
/// the override airframe's seat position comes with it — otherwise the
/// lateral panel shift and wrap-around edge art never appear in iteration
/// renders.
pub(crate) fn effective_seat_lateral(vehicle: &cg_core::VehicleProfile) -> i32 {
    if let Some(value) = flag_value("--cockpit").or_else(|| flag_value("--cockpit-style")) {
        if let Some(spec) = cg_aircraft::resolve(&value) {
            return (spec.profile)().seat_lateral_offset;
        }
    }
    vehicle.seat_lateral_offset
}

/// Resolve the interactive world renderer. `[enhancements] gpu_renderer`
/// selects the experimental GPU path; everything else keeps the canonical
/// CPU default.
pub(crate) fn configured_renderer() -> RendererMode {
    let config = crate::config_store::load_config();
    if config
        .as_ref()
        .is_some_and(|config| config.bool_or("enhancements", crate::config_store::GPU_RENDERER_KEY, false))
    {
        RendererMode::Gpu
    } else {
        RendererMode::Cpu
    }
}

/// Parse `--collisions-off` (or `--no-collisions`) from the process
/// arguments. Testing affordance: disables player/helicopter collision
/// damage and object-impact response so flight can be exercised without
/// collision interference - terrain contact still clamps position so the
/// airframe cannot sink through the heightfield.
pub(crate) fn cli_collisions_off() -> bool {
    cli_args()
        .iter()
        .any(|arg| arg == "--collisions-off" || arg == "--no-collisions")
}

/// Parse `--fps` (or `--show-fps`) from the process arguments. Diagnostic
/// overlay: draws a rolling one-second presented-frame-rate readout in the
/// upper-right corner of the mission framebuffer.
pub(crate) fn cli_show_fps() -> bool {
    cli_args()
        .iter()
        .any(|arg| arg == "--fps" || arg == "--show-fps")
}

/// Read the value of a `--name <value>` or `--name=<value>` flag pair.
fn flag_value(flag: &str) -> Option<String> {
    let args: Vec<String> = cli_args();
    let prefix = format!("{flag}=");
    for (index, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix(&prefix) {
            return Some(value.to_string());
        }
        if arg == flag {
            if let Some(value) = args.get(index + 1) {
                return Some(value.clone());
            }
        }
    }
    None
}

/// Read a non-negative integer flag in either `--flag <value>` or
/// `--flag=<value>` form. Malformed and missing values are warnings rather
/// than silent enablement: impairment is a debugging affordance whose
/// active state must be obvious from the invocation and startup output.
fn numeric_flag_value_from(args: &[String], flag: &str) -> Option<u64> {
    let prefix = format!("{flag}=");
    for (index, arg) in args.iter().enumerate() {
        let value = if let Some(value) = arg.strip_prefix(&prefix) {
            value
        } else if arg == flag {
            match args.get(index + 1) {
                Some(value) => value.as_str(),
                None => {
                    eprintln!("warning: {flag} expects a non-negative integer value");
                    return None;
                }
            }
        } else {
            continue;
        };
        return match value.parse::<u64>() {
            Ok(parsed) => Some(parsed),
            Err(_) => {
                eprintln!("warning: {flag} expects a non-negative integer, got {value:?}");
                None
            }
        };
    }
    None
}

fn net_impairment_from_args(args: &[String]) -> crate::net_client::NetImpairmentConfig {
    let loss_pct = numeric_flag_value_from(args, "--net-loss-pct").unwrap_or(0);
    if loss_pct > 100 {
        eprintln!("warning: --net-loss-pct clamps values above 100 to 100");
    }
    crate::net_client::NetImpairmentConfig {
        delay_ms: numeric_flag_value_from(args, "--net-delay-ms").unwrap_or(0),
        jitter_ms: numeric_flag_value_from(args, "--net-jitter-ms").unwrap_or(0),
        loss_pct: loss_pct.min(100) as u8,
    }
}

/// Explicit UDP impairment controls for multiplayer clients:
/// `--net-delay-ms <N>` adds fixed one-way latency, `--net-jitter-ms <N>`
/// adds an independent uniform 0..N ms delay per datagram, and
/// `--net-loss-pct <N>` drops N percent of datagrams. All default to zero;
/// these flags are the only way impairment is enabled.
pub(crate) fn cli_net_impairment() -> crate::net_client::NetImpairmentConfig {
    let args: Vec<String> = cli_args();
    net_impairment_from_args(&args)
}

/// Multiplayer join parameters from `--connect <host:port>` plus the
/// `--lobby`/`--name`/`--password` companions. Returns None when `--connect`
/// is absent.
#[derive(Debug, Clone)]
pub(crate) struct ConnectOptions {
    pub addr: String,
    pub lobby_id: u32,
    pub name: String,
    pub password: String,
}

pub(crate) fn cli_connect() -> Option<ConnectOptions> {
    let addr = flag_value("--connect")?;
    Some(ConnectOptions {
        addr,
        lobby_id: flag_value("--lobby")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0),
        name: flag_value("--name").unwrap_or_else(|| "player".to_string()),
        password: flag_value("--password").unwrap_or_default(),
    })
}

/// `--headless` selects the scripted, windowless client driver used by the
/// automated two-client integration test.
pub(crate) fn cli_headless() -> bool {
    cli_args().iter().any(|arg| arg == "--headless")
}

/// `--script <name>`: the headless flight script (`idle`, `hover`,
/// `sortie`). Defaults to `idle`.
pub(crate) fn cli_script() -> String {
    flag_value("--script").unwrap_or_else(|| "idle".to_string())
}

/// `--max-frames <N>`: headless tick budget before a clean EXIT.
pub(crate) fn cli_max_frames() -> u32 {
    flag_value("--max-frames")
        .and_then(|v| v.parse().ok())
        .unwrap_or(600)
}

/// `--render-headless` renders every scripted headless quantum into the
/// indexed framebuffer. This is validation instrumentation: it lets the
/// automated thin-client measurements include the real presentation cost
/// without opening a window.
pub(crate) fn cli_render_headless() -> bool {
    cli_args().iter().any(|arg| arg == "--render-headless")
}

/// `--debrief` (debug-frame only): latch a player-down terminal cause before
/// the captured frame so the render carries the oracle boxed `>STAT` debrief
/// page and MDOA banner. Validation instrumentation for the mission-end
/// overlay compositing path.
pub(crate) fn cli_debrief() -> bool {
    cli_args().iter().any(|arg| arg == "--debrief")
}

/// `--debrief-pilot <name>`: pilot name for the `--debrief` capture's `|$@`
/// title expansion. Direct launches have no career context, so the session
/// default is empty.
pub(crate) fn cli_debrief_pilot() -> Option<String> {
    flag_value("--debrief-pilot")
}

/// `--render-extra-delay-ms <N>` adds a deliberate presentation-cost delay
/// inside the scripted headless frame. Validation instrumentation only: it
/// creates a slow-renderer client without changing network or simulation
/// behavior, so recovery tests can prove the server and remote replicas do
/// not wait for that renderer.
pub(crate) fn cli_render_extra_delay_ms() -> u64 {
    let args: Vec<String> = cli_args();
    numeric_flag_value_from(&args, "--render-extra-delay-ms").unwrap_or(0)
}

/// Resolve `[assets] dir` when present. The key is install data rather
/// than a process output path, so relative values are anchored to the
/// config file that supplied them.
fn configured_asset_dir_from(
    config: Option<&cg_core::Config>,
    config_base_dir: &Path,
) -> Option<PathBuf> {
    config
        .and_then(|config| config.get("assets", "dir"))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| crate::config_store::resolve_config_relative_path(config_base_dir, value))
}

fn default_pff_path_from(
    config: Option<&cg_core::Config>,
    config_base_dir: &Path,
    paths: &crate::config_store::ProcessPaths,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(dir) = configured_asset_dir_from(config, config_base_dir) {
        return dir.join("Cgold.pff");
    }
    for dir in [&paths.executable_dir, &paths.working_dir] {
        for name in ["Cgold.pff", "CGOLD.PFF"] {
            let candidate = dir.join(name);
            if exists(&candidate) {
                return candidate;
            }
        }
    }
    paths.executable_dir.join("Cgold.pff")
}

/// A positional archive argument is the legacy `.pff` positional form.
/// Shorthand mission invocation uses the same slot for a mission stem, so
/// non-archive values must not suppress portable default discovery.
pub(crate) fn positional_archive_path(args: &[String]) -> Option<String> {
    args.get(2)
        .filter(|value| value.to_ascii_lowercase().ends_with(".pff"))
        .cloned()
}

/// Default primary archive path. An explicit `[assets] dir` wins; without
/// one the portable install copy beside the executable is preferred, then a
/// working-directory copy. If neither exists, the executable-side portable
/// path is returned so the startup error names the expected location.
pub(crate) fn default_pff_path() -> String {
    let loaded = crate::config_store::load_host_config();
    let paths = crate::config_store::process_paths();
    default_pff_path_from(
        loaded.config.as_ref(),
        &loaded.location.base_dir,
        &paths,
        |path| path.is_file(),
    )
    .to_string_lossy()
    .into_owned()
}

/// `--report <path>`: headless session report destination (JSON).
pub(crate) fn cli_report_path() -> Option<String> {
    flag_value("--report")
}

/// `--netplay-log <path>`: opt-in multiplayer diagnostic log destination.
/// Network play is silent unless this explicit process argument is present.
pub(crate) fn cli_netplay_log_path() -> Option<String> {
    flag_value("--netplay-log")
}

/// Parse explicit framebuffer capture tick overrides in
/// `FRAME=TICK,FRAME=TICK` form.  Frame numbers are the one-based recording
/// generation numbers used in canonical capture filenames; ticks are one-based
/// post-step mission ticks.  Overrides are empirical oracle-alignment data:
/// the oracle capture probe stops at the producer-side playback boundary and
/// then captures the next completed render, so its capture phase does not in
/// general coincide with the ideal `11+12N` generation-boundary cadence.
pub(crate) fn parse_frame_dump_ticks(text: &str) -> Result<Vec<(usize, i64)>, String> {
    let mut out = Vec::new();
    for part in text.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (frame, tick) = part.split_once('=').ok_or_else(|| {
            "--frame-dump-ticks expects FRAME=TICK comma-separated pairs".to_string()
        })?;
        let frame = frame
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| *value != 0)
            .ok_or_else(|| {
                "--frame-dump-ticks frame numbers must be positive integers".to_string()
            })?;
        let tick = tick
            .trim()
            .parse::<i64>()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| {
                "--frame-dump-ticks mission ticks must be positive integers".to_string()
            })?;
        out.push((frame, tick));
    }
    if out.is_empty() {
        return Err("--frame-dump-ticks requires at least one FRAME=TICK pair".to_string());
    }
    Ok(out)
}

/// Parse a mission resolution in `WIDTHxHEIGHT` form. Dimensions are the
/// internal indexed framebuffer; presentation scaling remains the shell's
/// concern. The accepted range is deliberately generous for validation
/// captures while preventing zero-sized or absurd allocations.
pub(crate) fn parse_resolution(text: &str) -> Option<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let (width, height) = lower.split_once('x')?;
    let width = width.trim().parse::<usize>().ok()?;
    let height = height.trim().parse::<usize>().ok()?;
    ((64..=4096).contains(&width) && (64..=4096).contains(&height)).then_some((width, height))
}

/// Parse `--resolution WIDTHxHEIGHT` or `--resolution=WIDTHxHEIGHT` anywhere
/// on the command line. This deliberately uses the same free-form scanning
/// pattern as the other prototype flags because mission arguments are
/// positional.
pub(crate) fn cli_resolution_override() -> Option<(usize, usize)> {
    let args: Vec<String> = cli_args();
    for (index, arg) in args.iter().enumerate() {
        if let Some(value) = arg.strip_prefix("--resolution=") {
            match parse_resolution(value) {
                Some(dimensions) => return Some(dimensions),
                None => eprintln!(
                    "warning: unknown --resolution value {value:?} - expected WIDTHxHEIGHT"
                ),
            }
        } else if arg == "--resolution" {
            match args
                .get(index + 1)
                .and_then(|value| parse_resolution(value))
            {
                Some(dimensions) => return Some(dimensions),
                None => eprintln!("warning: --resolution expects WIDTHxHEIGHT"),
            }
        }
    }
    None
}

/// Curated frontend/menu resolution choices. The parser and renderer accept
/// a much wider arbitrary `WIDTHxHEIGHT` range; these are the exposed menu
/// steps, including every resolution covered by the render regression matrix
/// plus common legacy/desktop aspect ratios. Hand-edited custom resolutions
/// remain valid config values even when they are outside this cycling list.
pub(crate) const RESOLUTION_OPTIONS: &[(usize, usize)] = &[
    (320, 200),
    (640, 400),
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 800),
    (1600, 900),
    (1600, 1000),
    (1900, 1200),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
];

/// FONTMGR variable index for `Z` - the retail video-class byte stored in
/// `C3.SAV` (oracle default 3).
pub(crate) const RETAIL_VIDEO_CLASS_INDEX: usize = 26;

/// Retail video-class for a framebuffer width. `font_resolution_class_update`
/// (004b14e2) assigns classes 0..=3 from screen-width thresholds 399, 639
/// and 799; the same classes are what the retail `Z` preference byte stores,
/// so mirroring this value keeps `C3.SAV` retail-compatible for any of the
/// extended resolutions.
pub(crate) fn retail_video_class(width: usize) -> u8 {
    (width > 399) as u8 + (width > 639) as u8 + (width > 799) as u8
}

/// Cycle the exposed resolution list. Custom hand-edited values are treated
/// as lying at their nearest pixel-count position rather than being erased
/// merely because they are not one of the curated rows.
pub(crate) fn cycle_resolution_option(current: (usize, usize), forward: bool) -> (usize, usize) {
    if let Some(index) = RESOLUTION_OPTIONS
        .iter()
        .position(|&entry| entry == current)
    {
        let next = if forward {
            (index + 1) % RESOLUTION_OPTIONS.len()
        } else if index == 0 {
            RESOLUTION_OPTIONS.len() - 1
        } else {
            index - 1
        };
        return RESOLUTION_OPTIONS[next];
    }
    let pixels = current.0 * current.1;
    let nearest = RESOLUTION_OPTIONS
        .iter()
        .enumerate()
        .min_by_key(|(_, option)| (option.0 * option.1).abs_diff(pixels))
        .map(|(index, _)| index)
        .unwrap_or(0);
    let next = if forward {
        (nearest + 1) % RESOLUTION_OPTIONS.len()
    } else if nearest == 0 {
        RESOLUTION_OPTIONS.len() - 1
    } else {
        nearest - 1
    };
    RESOLUTION_OPTIONS[next]
}

/// Configured framebuffer resolution without command-line or legacy-scale
/// overrides. This is the value the frontend video menu owns and writes.
pub(crate) fn configured_file_resolution() -> Option<(usize, usize)> {
    let config = crate::config_store::load_config()?;
    if let Some(parsed) = config.get("video", "resolution").and_then(parse_resolution) {
        return Some(parsed);
    }
    if let (Some(width), Some(height)) = (
        config
            .get("video", "width")
            .and_then(|value| value.parse::<usize>().ok()),
        config
            .get("video", "height")
            .and_then(|value| value.parse::<usize>().ok()),
    ) {
        if (64..=4096).contains(&width) && (64..=4096).contains(&height) {
            return Some((width, height));
        }
    }
    None
}

/// Resolve mission framebuffer dimensions. The default is 1280×800,
/// a 4× upscale of the prototype's 320×200 logical raster. Precedence:
/// command line, then an explicit legacy positional scale multiplier, then
/// `[video] resolution`/`width`+`height` in comanche.cfg, then the default.
pub(crate) fn mission_resolution(legacy_mult: Option<usize>) -> (usize, usize) {
    let mut dimensions = legacy_mult
        .map(|mult| (320 * mult, 200 * mult))
        .unwrap_or((1280, 800));
    if legacy_mult.is_none() {
        if let Some(parsed) = configured_file_resolution() {
            dimensions = parsed;
        }
    }
    if let Some(parsed) = cli_resolution_override() {
        dimensions = parsed;
    }
    dimensions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset_test_paths() -> crate::config_store::ProcessPaths {
        crate::config_store::ProcessPaths {
            working_dir: PathBuf::from("working"),
            executable_dir: PathBuf::from("executable"),
        }
    }

    #[test]
    fn configured_asset_dir_is_relative_to_the_config_file() {
        let paths = asset_test_paths();
        let config = cg_core::Config::parse("[assets]\ndir = archives\n");
        let config_base = Path::new("config-home");
        let resolved = default_pff_path_from(Some(&config), config_base, &paths, |_| true);
        assert_eq!(
            resolved,
            config_base.join("archives").join("Cgold.pff")
        );
    }

    #[test]
    fn configured_absolute_asset_dir_stays_absolute() {
        let paths = asset_test_paths();
        let absolute = std::env::temp_dir().join("comanche-configured-assets");
        let text = format!("[assets]\ndir = {}\n", absolute.to_string_lossy());
        let config = cg_core::Config::parse(&text);
        let resolved = default_pff_path_from(Some(&config), Path::new("config-home"), &paths, |_| {
            false
        });
        assert_eq!(resolved, absolute.join("Cgold.pff"));
    }

    #[test]
    fn portable_archive_discovery_prefers_executable_then_working_directory() {
        let paths = asset_test_paths();
        let executable_archive = paths.executable_dir.join("Cgold.pff");
        let working_archive = paths.working_dir.join("Cgold.pff");

        let both = default_pff_path_from(None, &paths.executable_dir, &paths, |path| {
            path == executable_archive || path == working_archive
        });
        assert_eq!(both, executable_archive);

        let working_only = default_pff_path_from(None, &paths.executable_dir, &paths, |path| {
            path == working_archive
        });
        assert_eq!(working_only, working_archive);
    }

    #[test]
    fn archive_discovery_falls_back_to_the_portable_executable_path() {
        let paths = asset_test_paths();
        let resolved = default_pff_path_from(None, &paths.executable_dir, &paths, |_| false);
        assert_eq!(resolved, paths.executable_dir.join("Cgold.pff"));
    }

    #[test]
    fn configured_asset_dir_overrides_portable_archive_discovery() {
        let paths = asset_test_paths();
        let config = cg_core::Config::parse("[assets]\ndir = configured\n");
        let portable = paths.executable_dir.join("Cgold.pff");
        let resolved = default_pff_path_from(
            Some(&config),
            Path::new("config-home"),
            &paths,
            |path| path == portable,
        );
        assert_eq!(
            resolved,
            Path::new("config-home").join("configured").join("Cgold.pff")
        );
    }

    #[test]
    fn positional_archive_detection_distinguishes_mission_shorthand() {
        let legacy = vec![
            "comanche".to_string(),
            "mission".to_string(),
            "archives/CGOLD.PFF".to_string(),
            "C1M1".to_string(),
        ];
        assert_eq!(
            positional_archive_path(&legacy),
            Some("archives/CGOLD.PFF".to_string())
        );

        let shorthand = vec![
            "comanche".to_string(),
            "mission".to_string(),
            "C1M1".to_string(),
        ];
        assert_eq!(positional_archive_path(&shorthand), None);
    }

    #[test]
    fn cockpit_style_follows_the_flown_airframe() {
        assert_eq!(
            configured_cockpit_style(&cg_core::VehicleProfile::COMANCHE),
            CockpitStyle::Comanche
        );
        let apache = cg_core::VehicleProfile {
            model_asset: "APACHE.AI",
            ..cg_core::VehicleProfile::COMANCHE
        };
        assert_eq!(configured_cockpit_style(&apache), CockpitStyle::Apache);
        let gazelle = cg_core::VehicleProfile {
            model_asset: "GAZELLE.AI",
            ..apache
        };
        assert_eq!(configured_cockpit_style(&gazelle), CockpitStyle::Gazelle);
        let blackhawk = cg_core::VehicleProfile {
            model_asset: "MH60BLCK.AI",
            ..apache
        };
        assert_eq!(configured_cockpit_style(&blackhawk), CockpitStyle::Blackhawk);
        // Airframes without a bespoke panel fall back to the retail cockpit.
        let buff = cg_core::VehicleProfile {
            model_asset: "PLAYBUFF.AI",
            ..apache
        };
        assert_eq!(configured_cockpit_style(&buff), CockpitStyle::Comanche);
    }

    #[test]
    fn resolution_cycle_wraps_and_preserves_regression_matrix_entries() {
        for pinned in [(640, 480), (1024, 768), (1280, 800), (1900, 1200)] {
            assert!(RESOLUTION_OPTIONS.contains(&pinned));
        }
        assert_eq!(cycle_resolution_option((1280, 800), true), (1600, 900));
        assert_eq!(cycle_resolution_option((1280, 800), false), (1280, 720));
        assert_eq!(
            cycle_resolution_option(RESOLUTION_OPTIONS[0], false),
            *RESOLUTION_OPTIONS.last().unwrap()
        );
        assert_eq!(
            cycle_resolution_option(*RESOLUTION_OPTIONS.last().unwrap(), true),
            RESOLUTION_OPTIONS[0]
        );
    }

    #[test]
    fn resolution_cycle_reenters_the_list_near_custom_dimensions() {
        // 1366x768 is a valid hand-edited config value but not a curated row.
        // It re-enters near its pixel-count class rather than jumping to the
        // first row or being treated as invalid.
        assert_eq!(cycle_resolution_option((1366, 768), true), (1600, 900));
        assert_eq!(cycle_resolution_option((1366, 768), false), (1280, 720));
    }

    #[test]
    fn net_impairment_flags_accept_split_and_equals_forms() {
        let args = vec![
            "comanche".to_string(),
            "menu".to_string(),
            "--net-delay-ms".to_string(),
            "25".to_string(),
            "--net-jitter-ms=40".to_string(),
            "--net-loss-pct".to_string(),
            "7".to_string(),
        ];
        let config = net_impairment_from_args(&args);
        assert_eq!(config.delay_ms, 25);
        assert_eq!(config.jitter_ms, 40);
        assert_eq!(config.loss_pct, 7);
    }

    #[test]
    fn net_impairment_defaults_off_and_clamps_loss_percentage() {
        let disabled = net_impairment_from_args(&["comanche".to_string(), "menu".to_string()]);
        assert_eq!(disabled.delay_ms, 0);
        assert_eq!(disabled.jitter_ms, 0);
        assert_eq!(disabled.loss_pct, 0);

        let clamped =
            net_impairment_from_args(&["comanche".to_string(), "--net-loss-pct=150".to_string()]);
        assert_eq!(clamped.loss_pct, 100);
    }
}
