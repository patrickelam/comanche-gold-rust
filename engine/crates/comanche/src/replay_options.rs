use crate::cli_config::{parse_frame_dump_ticks, parse_resolution};

#[derive(Debug, Clone)]
pub(crate) struct ReplayOptions {
    pub(crate) recording: String,
    pub(crate) pff: String,
    pub(crate) trace: Option<String>,
    pub(crate) event_trace: Option<String>,
    pub(crate) semantic_trace: Option<String>,
    pub(crate) digest_interval: usize,
    pub(crate) max_frames: Option<usize>,
    pub(crate) input_transitions: bool,
    /// Validation-only cadence matching the debugger probe artifacts: consume
    /// one recording frame per simulation tick rather than the stock replay
    /// cadence of one input generation per twelve ticks.
    pub(crate) per_tick_input: bool,
    pub(crate) wind_rng_seed: Option<u32>,
    pub(crate) wind_jitter_seed: Option<u32>,
    pub(crate) rng_bump_frames: Vec<usize>,
    pub(crate) frame_dump: Option<String>,
    pub(crate) frame_dump_frames: Vec<usize>,
    pub(crate) frame_dump_ticks: Vec<(usize, i64)>,
    pub(crate) frame_dump_size: (usize, usize),
    /// Emit one `rng_draw` event row per shared master-RNG consumption into
    /// the event trace - the per-tick consumer ledger.
    pub(crate) rng_ledger: bool,
    /// Explicit opt-in for the `enhanced_rockets` gameplay enhancement.
    /// Replay defaults to stock oracle behavior regardless of the local
    /// comanche.cfg `[enhancements]` settings; this flag is the only way a
    /// recording replay runs the enhanced rocket aim channels.
    pub(crate) enhanced_rockets: bool,
    /// Explicit opt-in for the `enhanced_cannon` gameplay enhancement.
    /// Replay defaults to stock oracle fire control regardless of the local
    /// comanche.cfg `[enhancements]` settings; this flag is the only way a
    /// recording replay runs cannon target leading.
    pub(crate) enhanced_cannon: bool,
    /// Explicit opt-in for the `enhanced_hellfires` gameplay enhancement:
    /// normal Hellfire-slot launches use the retail GPS/Sidewinder
    /// fire-and-forget guidance law without changing loadout lanes. Replay
    /// defaults to stock regardless of local config.
    pub(crate) enhanced_hellfires: bool,
    /// Explicit opt-in for the non-oracle render-distance presets.
    /// Replay defaults to the stock rendering path regardless of the local
    /// `comanche.cfg` `[enhancements]` settings; these are the only way a
    /// recording replay renders the extended-range presentation. Holds the
    /// preset level (0-8) applied to BOTH channels; the bare flag selects
    /// level 3, the 2x preset. `enhanced_terrain`/`enhanced_objects` are
    /// optional per-channel overrides for exercising one side alone.
    pub(crate) enhanced_render: u8,
    pub(crate) enhanced_terrain: Option<u8>,
    pub(crate) enhanced_objects: Option<u8>,
    /// Explicit opt-in gameplay tuning profile. Replay defaults to stock
    /// regardless of the local `comanche.cfg` `[tuning]` settings; this is
    /// the only way a recording replay runs tuned health/range/ammo or
    /// weapon-category suppression. `None` is stock.
    pub(crate) gameplay_tuning: Option<cg_core::sim::GameplayTuning>,
}

/// Parse a `--gameplay-tuning` spec: `;`-separated `side.field=value`
/// assignments where side is `player`/`allies`/`enemies`, field is
/// `health`/`range`/`ammo` (bounded 25-step percentages, 100 = stock, ammo
/// also accepts 0) or `weapons` (comma-separated disabled weapon tokens:
/// `cannon`, `rockets`, `stingers`, `hellfires`, `sidewinders`,
/// `artillery`, `ground_missiles`). Example:
/// `player.health=200;enemies.weapons=cannon,stingers`.
fn parse_gameplay_tuning_spec(spec: &str) -> Result<cg_core::sim::GameplayTuning, String> {
    use cg_core::sim::{weapon_toggle, GameplayTuning, TuningSide};
    let mut tuning = GameplayTuning::stock();
    for assignment in spec.split(';') {
        let assignment = assignment.trim();
        if assignment.is_empty() {
            continue;
        }
        let (lhs, rhs) = assignment.split_once('=').ok_or_else(|| {
            format!("--gameplay-tuning assignment {assignment:?} expects side.field=value")
        })?;
        let (side_name, field) = lhs
            .split_once('.')
            .ok_or_else(|| format!("--gameplay-tuning key {lhs:?} expects side.field"))?;
        let side = TuningSide::ALL
            .iter()
            .copied()
            .find(|s| s.name() == side_name)
            .ok_or_else(|| format!("--gameplay-tuning unknown side {side_name:?}"))?;
        let group = tuning.group_mut(side);
        match field {
            "health" | "range" | "ammo" => {
                let value: u16 = rhs
                    .trim()
                    .parse()
                    .map_err(|_| format!("--gameplay-tuning {lhs} expects an integer percent"))?;
                match field {
                    "health" => group.health_percent = value,
                    "range" => group.range_percent = value,
                    _ => group.ammo_percent = value,
                }
            }
            "weapons" => {
                let mut disabled = 0u8;
                for token in rhs.split(',') {
                    let token = token.trim();
                    if token.is_empty() {
                        continue;
                    }
                    let bit = weapon_toggle::bit_for_name(token).ok_or_else(|| {
                        format!("--gameplay-tuning unknown weapon token {token:?}")
                    })?;
                    disabled |= bit;
                }
                group.disabled_weapons = disabled;
            }
            _ => return Err(format!("--gameplay-tuning unknown field {field:?}")),
        }
    }
    if !tuning.is_valid() {
        return Err("--gameplay-tuning profile fails bounds validation (health/range 25-400 step 25, ammo 0-400 step 25)".to_string());
    }
    Ok(tuning)
}

/// Parse the explicit replay CLI. The first positional argument is always
/// the recording artifact; unlike the legacy positional subcommands, the PFF
/// path is named so a `.REC` path is never mistaken for an archive.
pub(crate) fn parse_replay_options(args: &[String]) -> Result<ReplayOptions, String> {
    let recording = args
        .get(2)
        .cloned()
        .ok_or_else(|| "usage: comanche replay <recording.rec|artifact.json> [--pff PATH] [--trace PATH|-] [--event-trace PATH|-] [--digest-interval N] [--max-frames N] [--input-transitions] [--per-tick-input] [--frame-dump DIR] [--frame-dump-frames N,N,...] [--frame-dump-ticks FRAME=TICK,FRAME=TICK,...] [--frame-dump-size WIDTHxHEIGHT] [--rng-ledger] [--enhanced-rockets] [--advanced-cannon] [--enhanced-hellfires] [--enhanced-render[=LEVEL]] [--terrain-render[=LEVEL]] [--object-render[=LEVEL]] [--gameplay-tuning SPEC]".to_string())?;
    let mut options = ReplayOptions {
        recording,
        pff: crate::cli_config::default_pff_path(),
        trace: None,
        event_trace: None,
        semantic_trace: None,
        digest_interval: 60,
        max_frames: None,
        input_transitions: false,
        per_tick_input: false,
        wind_rng_seed: None,
        wind_jitter_seed: None,
        rng_bump_frames: Vec::new(),
        frame_dump: None,
        frame_dump_frames: Vec::new(),
        frame_dump_ticks: Vec::new(),
        // The oracle install used for framebuffer validation runs its logical
        // software framebuffer at 640x480.
        frame_dump_size: (640, 480),
        rng_ledger: false,
        enhanced_rockets: false,
        enhanced_cannon: false,
        enhanced_hellfires: false,
        enhanced_render: 0,
        enhanced_terrain: None,
        enhanced_objects: None,
        gameplay_tuning: None,
    };
    let mut index = 3;
    'args: while index < args.len() {
        let arg = &args[index];
        if arg == "--input-transitions" {
            options.input_transitions = true;
            index += 1;
            continue;
        }
        if arg == "--per-tick-input" {
            options.per_tick_input = true;
            index += 1;
            continue;
        }
        if arg == "--rng-ledger" {
            options.rng_ledger = true;
            index += 1;
            continue;
        }
        if arg == "--enhanced-render" {
            // Bare flag keeps the original on/off preset's 2x level.
            options.enhanced_render = crate::mission_objects::RENDER_DISTANCE_LEGACY_TRUE_LEVEL;
            index += 1;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--enhanced-render=") {
            options.enhanced_render = value
                .parse::<u8>()
                .map_err(|_| "--enhanced-render expects a level 0-8".to_string())?
                .min(crate::mission_objects::RENDER_DISTANCE_LEVEL_COUNT as u8 - 1);
            index += 1;
            continue;
        }
        for (flag, slot) in [
            ("--terrain-render", &mut options.enhanced_terrain),
            ("--object-render", &mut options.enhanced_objects),
        ] {
            if arg == flag {
                *slot = Some(crate::mission_objects::RENDER_DISTANCE_LEGACY_TRUE_LEVEL);
                index += 1;
                continue 'args;
            }
            if let Some(value) = arg.strip_prefix(&format!("{flag}=")) {
                *slot = Some(
                    value
                        .parse::<u8>()
                        .map_err(|_| format!("{flag} expects a level 0-8"))?
                        .min(crate::mission_objects::RENDER_DISTANCE_LEVEL_COUNT as u8 - 1),
                );
                index += 1;
                continue 'args;
            }
        }
        if arg == "--enhanced-rockets" {
            options.enhanced_rockets = true;
            index += 1;
            continue;
        }
        if arg == "--advanced-cannon" {
            options.enhanced_cannon = true;
            index += 1;
            continue;
        }
        if arg == "--enhanced-hellfires" {
            options.enhanced_hellfires = true;
            index += 1;
            continue;
        }
        let (name, inline) = arg
            .split_once('=')
            .map(|(name, value)| (name, Some(value.to_string())))
            .unwrap_or((arg.as_str(), None));
        let take_value = |index: &mut usize| -> Result<String, String> {
            if let Some(value) = inline.clone() {
                return Ok(value);
            }
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("{name} expects a value"))
        };
        match name {
            "--pff" => options.pff = take_value(&mut index)?,
            "--trace" => options.trace = Some(take_value(&mut index)?),
            "--event-trace" => options.event_trace = Some(take_value(&mut index)?),
            "--semantic-trace" => options.semantic_trace = Some(take_value(&mut index)?),
            "--digest-interval" => {
                options.digest_interval = take_value(&mut index)?
                    .parse()
                    .map_err(|_| "--digest-interval expects a positive integer".to_string())?;
            }
            "--max-frames" => {
                options.max_frames = Some(
                    take_value(&mut index)?
                        .parse()
                        .map_err(|_| "--max-frames expects a positive integer".to_string())?,
                );
            }
            "--wind-rng-seed" => {
                let value = take_value(&mut index)?;
                options.wind_rng_seed = Some(
                    u32::from_str_radix(value.trim_start_matches("0x"), 16)
                        .or_else(|_| value.parse::<u32>())
                        .map_err(|_| "--wind-rng-seed expects a hex or decimal u32".to_string())?,
                );
            }
            "--wind-jitter-seed" => {
                let value = take_value(&mut index)?;
                options.wind_jitter_seed = Some(
                    u32::from_str_radix(value.trim_start_matches("0x"), 16)
                        .or_else(|_| value.parse::<u32>())
                        .map_err(|_| {
                            "--wind-jitter-seed expects a hex or decimal u32".to_string()
                        })?,
                );
            }
            "--rng-bump-after" => {
                options.rng_bump_frames = take_value(&mut index)?
                    .split(',')
                    .map(|part| {
                        part.trim().parse::<usize>().map_err(|_| {
                            "--rng-bump-after expects comma-separated frame numbers".to_string()
                        })
                    })
                    .collect::<Result<_, _>>()?;
            }
            "--gameplay-tuning" => {
                options.gameplay_tuning =
                    Some(parse_gameplay_tuning_spec(&take_value(&mut index)?)?);
            }
            "--frame-dump" => options.frame_dump = Some(take_value(&mut index)?),
            "--frame-dump-frames" => {
                options.frame_dump_frames = take_value(&mut index)?
                    .split(',')
                    .map(|part| {
                        part.trim().parse::<usize>().map_err(|_| {
                            "--frame-dump-frames expects comma-separated frame numbers".to_string()
                        })
                    })
                    .collect::<Result<_, _>>()?;
            }
            "--frame-dump-ticks" => {
                options.frame_dump_ticks = parse_frame_dump_ticks(&take_value(&mut index)?)?;
            }
            "--frame-dump-size" => {
                let value = take_value(&mut index)?;
                options.frame_dump_size = parse_resolution(&value)
                    .ok_or_else(|| "--frame-dump-size expects WIDTHxHEIGHT".to_string())?;
            }
            // Consumed globally by cli_config::configured_cockpit_style for
            // cockpit-art iteration renders; the replay options themselves
            // only need to tolerate the flag pair in the argument stream.
            "--cockpit" | "--cockpit-style" => {
                let _ = take_value(&mut index)?;
            }
            _ => return Err(format!("unknown replay option {arg:?}")),
        }
        index += 1;
    }
    if options.digest_interval == 0 {
        return Err("--digest-interval must be nonzero".to_string());
    }
    Ok(options)
}
