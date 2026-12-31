//! comanche engine library: the whole game host - menu frontend, mission
//! session, replay, networking, audio, and rendering glue - exposed as a
//! library so alternative frontends (the browser wasm bundle) can drive it
//! without the native CLI shell. `main.rs` is thin argv wiring over this.

pub mod aircraft_preview;
pub mod asset_stack;
pub mod audio;
pub mod bar0;
pub mod camera;
pub mod cinematic;
pub mod cli_config;
pub mod cockpit;
pub mod config_store;
pub mod damage_diagram;
pub mod debug_tools;
pub mod draw2d;
pub mod fontmgr;
pub mod frontend_visuals;
pub mod helicopters;
pub mod hud;
pub mod input;
pub mod menu_app;
pub mod mfd;
pub mod midi_music;
pub mod mission_audio;
pub mod mission_end;
pub mod mission_gpu;
pub mod mission_objects;
pub mod mission_session;
pub mod mission_setup;
pub mod mission_visuals;
pub mod prediction;
pub mod replica;
pub mod world_view;
pub mod music_audio;
pub mod music_input;
pub mod net_client;
pub mod preflight_screens;
pub mod replay_options;
pub mod replay_runner;
pub mod savefiles;
pub mod storage;
#[cfg(all(test, feature = "asset-tests"))]
mod session_tests;

// Compatibility re-exports for the cockpit folder move: consumers keep
// their historical `crate::cockpit_light`-style paths while the modules
// live under `cockpit/`. New code should use `crate::cockpit::light` etc.
pub(crate) use cockpit::{
    canvas as cockpit_canvas, custom as cockpit_custom, light as cockpit_light,
    plan as cockpit_plan,
};
