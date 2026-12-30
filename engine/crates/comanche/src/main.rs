//! comanche - the game binary. Thin wiring of the engine crates.
//!
//! Subcommands:
//!   render [stem] [outdir]         headless frame output (validation)
//!   mission [stem] [scale]         direct mission bypass for validation
//!   fort-rucker [scale]            direct C1M1 training mission shortcut
//!                                  (--resolution WIDTHxHEIGHT overrides scale/config)
//!   flyover [pff] [stem]           legacy interactive terrain viewer form
//!   menu [pff]                     menu shell; also the bare invocation
//!   debug-flight [stem]            headless flight-state diagnostic
//!   gamepad-probe [seconds]        list joystick/HOTAS axes and buttons
//!
//! `--config PATH` is global and may appear anywhere in the invocation.
//!

use cg_asset::Vfs;

mod aircraft_preview;
mod asset_stack;
mod audio;
mod bar0;
mod camera;
mod cinematic;
mod cli_config;
mod cockpit;
mod config_store;
mod damage_diagram;
mod debug_tools;
mod draw2d;
mod fontmgr;
mod frontend_visuals;
mod helicopters;
mod hud;
mod input;
mod menu_app;
mod mfd;
mod midi_music;
mod mission_audio;
mod mission_end;
mod mission_gpu;
mod mission_objects;
mod mission_session;
mod mission_setup;
mod mission_visuals;
mod prediction;
mod replica;
mod world_view;
mod music_audio;
mod music_input;
mod net_client;
mod preflight_screens;
mod replay_options;
mod replay_runner;
mod savefiles;
#[cfg(all(test, feature = "asset-tests"))]
mod session_tests;

use asset_stack::build_vfs;
use cli_config::mission_resolution;
use mission_session::run_mission_session;
use replay_options::parse_replay_options;
use replay_runner::run_replay;

// Compatibility re-exports for the cockpit folder move: consumers keep
// their historical `crate::cockpit_light`-style paths while the modules
// live under `cockpit/`. New code should use `crate::cockpit::light` etc.
pub(crate) use cockpit::{
    canvas as cockpit_canvas, custom as cockpit_custom, light as cockpit_light,
    plan as cockpit_plan,
};

fn main() {
    let raw_args: Vec<String> = std::env::args().collect();
    let args = config_store::args_without_config_override(&raw_args);
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("menu");
    if cmd == "gamepad-probe" {
        let seconds = match args.get(2) {
            Some(raw) => match raw.parse::<u64>() {
                Ok(seconds) => Some(seconds),
                Err(_) => {
                    eprintln!("gamepad-probe: seconds must be a non-negative integer");
                    std::process::exit(2);
                }
            },
            None => None,
        };
        cg_shell::probe_gamepads(seconds.map(std::time::Duration::from_secs));
        return;
    }
    let pff_path = cli_config::positional_archive_path(&args)
        .unwrap_or_else(cli_config::default_pff_path);
    let stem = args
        .get(3)
        .map(|s| s.clone())
        .unwrap_or_else(|| "MP01".to_string());
    let mut assets = if cmd == "replay" {
        Vfs::new()
    } else {
        build_vfs(&pff_path)
    };
    mission_session::configure_netplay_log(
        cli_config::cli_netplay_log_path().map(std::path::PathBuf::from),
    );

    // `comanche --connect <host:port> --lobby <id> --name <pilot> [--password <pw>]`
    // joins a cg-server lobby. `--headless --script <name> --max-frames <N>
    // --report <json>` selects the scripted windowless driver used by the
    // automated two-client integration test. UDP impairment is explicit and
    // disabled unless `--net-delay-ms <N>`, `--net-jitter-ms <N>`, or
    // `--net-loss-pct <N>` is present.
    if let Some(connect) = cli_config::cli_connect() {
        let result = if cli_config::cli_headless() {
            mission_session::run_multiplayer_headless(
                &mut assets,
                &connect,
                &cli_config::cli_script(),
                cli_config::cli_max_frames(),
                cli_config::cli_report_path().as_deref(),
                cli_config::cli_render_headless(),
            )
        } else {
            let (width, height) = cli_config::mission_resolution(None);
            mission_session::run_mission_session_multiplayer(&mut assets, &connect, width, height)
        };
        if let Err(error) = result {
            eprintln!("connect: {error}");
            std::process::exit(2);
        }
        return;
    }

    match cmd {
        "replay" => match parse_replay_options(&args).and_then(|options| run_replay(&options)) {
            Ok(()) => {}
            Err(error) => {
                eprintln!("replay: {error}");
                std::process::exit(2);
            }
        },
        "render" => {
            let legacy_archive = args
                .get(2)
                .map(|s| s.to_ascii_lowercase().ends_with(".pff"))
                .unwrap_or(false);
            let (mission_stem, out_arg) = if legacy_archive {
                (stem.as_str(), args.get(4))
            } else {
                (
                    args.get(2).map(|s| s.as_str()).unwrap_or("MP01"),
                    args.get(3),
                )
            };
            let out_dir = out_arg
                .map(|s| s.clone())
                .unwrap_or_else(|| "flyover".to_string());
            debug_tools::render_frames(&mut assets, mission_stem, &out_dir);
        }
        "flyover" | "mission" => {
            // Shorthand accepts `mission C1M1`; the legacy form
            // `mission <archive> <stem>` remains valid.
            let legacy_archive = args
                .get(2)
                .map(|s| s.to_ascii_lowercase().ends_with(".pff"))
                .unwrap_or(false);
            let (mission_stem, mult_arg) = if legacy_archive {
                (stem.as_str(), args.get(4))
            } else {
                (
                    args.get(2).map(|s| s.as_str()).unwrap_or("MP01"),
                    args.get(3),
                )
            };
            let mult = mult_arg.and_then(|s| s.parse().ok());
            let (width, height) = mission_resolution(mult);
            run_mission_session(&mut assets, mission_stem, width, height);
        }
        "fort-rucker" => {
            let mult = args.get(2).and_then(|s| s.parse().ok());
            let (width, height) = mission_resolution(mult);
            run_mission_session(&mut assets, "C1M1", width, height);
        }
        "debug-flight" => {
            let mission_stem = args.get(2).map(|s| s.as_str()).unwrap_or("C1M1");
            debug_tools::debug_flight(&mut assets, mission_stem);
        }
        "debug-assets" => {
            let mission_stem = args.get(2).map(|s| s.as_str()).unwrap_or("C1M1");
            debug_tools::debug_assets(&mut assets, mission_stem);
        }
        "debug-gpu-frame" => {
            // debug-gpu-frame <mission> <ticks> <out.png>
            let mission_stem = args.get(2).map(|s| s.as_str()).unwrap_or("C1M1");
            let ticks = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(30);
            let out = args
                .get(4)
                .map(|s| s.as_str())
                .unwrap_or("work/comanche-gpu-frame.png");
            let parse_u32 = |text: &str| {
                text.strip_prefix("0x")
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| text.parse().ok())
            };
            let mut camera_mode = None;
            let mut camera_yaw = None;
            let mut camera_pitch = None;
            let mut weather_mode = None;
            let mut option_index = 5;
            while option_index + 1 < args.len() {
                let value = &args[option_index + 1];
                match args[option_index].as_str() {
                    "--camera-mode" => camera_mode = parse_u32(value).map(|mode| mode as u8),
                    "--yaw" => camera_yaw = parse_u32(value),
                    "--pitch" => camera_pitch = parse_u32(value).map(|pitch| pitch as i32),
                    "--weather" => weather_mode = value.parse().ok(),
                    _ => {}
                }
                option_index += 2;
            }
            if let Err(error) = debug_tools::debug_gpu_frame(
                &mut assets,
                mission_stem,
                640,
                480,
                ticks,
                out,
                camera_mode,
                camera_yaw,
                camera_pitch,
                weather_mode,
            ) {
                eprintln!("debug-gpu-frame: {error}");
                std::process::exit(2);
            }
        }
        "debug-frame" => {
            let mission_stem = args.get(2).map(|s| s.as_str()).unwrap_or("C1M1");
            // Two positional forms are accepted:
            //   debug-frame <mission> <ticks> <out>
            //   debug-frame <mission> <scale> <out> <ticks>
            // The four-argument form is the scaled capture interface; the
            // three-argument form is the ordinary tick-count capture interface.
            let numeric = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1);
            let trailing_ticks = args.get(5).and_then(|s| s.parse().ok());
            let (mult, out, ticks) = if let Some(trailing_ticks) = trailing_ticks {
                (
                    numeric,
                    args.get(4)
                        .map(|s| s.as_str())
                        .unwrap_or("/tmp/comanche-debug-frame.ppm"),
                    trailing_ticks,
                )
            } else {
                (
                    1,
                    args.get(4)
                        .map(|s| s.as_str())
                        .unwrap_or("/tmp/comanche-debug-frame.ppm"),
                    numeric,
                )
            };
            debug_tools::debug_frame(&mut assets, mission_stem, mult, out, ticks);
        }
        "debug-menu" => {
            // debug-menu <pff> <record> <out.png|out.ppm>
            let record = args.get(3).map(|s| s.as_str()).unwrap_or("NAME");
            let out = args
                .get(4)
                .map(|s| s.as_str())
                .unwrap_or("../work/menu-capture.png");
            let game_dir = asset_stack::asset_dir(&pff_path);
            menu_app::capture_menu_frame(assets, game_dir, record, out);
        }
        "dump-frontend" => {
            // dump-frontend <pff> <outdir>
            let outdir = args
                .get(3)
                .map(|s| s.as_str())
                .unwrap_or("../analysis/frontend-captures/rust");
            let game_dir = asset_stack::asset_dir(&pff_path);
            menu_app::dump_frontend_corpus(assets, game_dir, outdir);
        }
        "dump-tick0" => {
            // dump-tick0 <pff> <stem> <out.json>
            let mission_stem = args.get(3).map(|s| s.as_str()).unwrap_or("C1M4");
            let out = args
                .get(4)
                .map(|s| s.as_str())
                .unwrap_or("../work/tick0-rust.json");
            debug_tools::dump_tick0(&mut assets, mission_stem, out);
        }
        "dump-audio-probe" => {
            // dump-audio-probe <out.json>
            let out = args
                .get(2)
                .map(|s| s.as_str())
                .unwrap_or("../work/audio-probe-rust.json");
            debug_tools::dump_audio_probe(out);
        }
        "menu" => {
            let game_dir = asset_stack::asset_dir(&pff_path);
            menu_app::menu(assets, game_dir);
        }
        other => {
            eprintln!("unknown subcommand {other:?} - expected render|flyover|mission|fort-rucker|debug-flight|menu");
            std::process::exit(2);
        }
    }
}
