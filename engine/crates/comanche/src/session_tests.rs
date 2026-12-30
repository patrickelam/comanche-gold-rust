use crate::asset_stack::build_vfs;
use crate::cli_config::{parse_frame_dump_ticks, parse_resolution, RendererMode};
use crate::draw2d::draw_fnt_centered;
use crate::mission_end::{
    mission_end_kind, objective_end_key_pressed, MissionEndCommand, MissionEndFlow, MissionEndKind,
};
use crate::mission_objects::{
    articulated_player_visual_object, first_object_binding_for_slot,
    first_object_binding_indices_by_slot, object_binding_matches_current_type, object_lod_depth_scale,
    object_view_plane_scale, player_visual_owner, sync_dynamic_object_render_bindings_into,
    sync_dynamic_object_render_bindings_view, visibility_plot_slot, visibility_plot_slot_scaled,
    ObjectRangeScale, ObjectRenderBinding, PlayerVisualOwner,
};
use crate::mission_session::{
    hud_target_position_for_renderer, team_link_state, MissionHostRequest, MissionSession, MissionView,
};
use crate::mission_setup::{
    atmosphere_names, build_mission_session, build_mission_session_sized,
    load_mission, load_mission_and_terrain, load_object_model,
    load_player_model, radar_objective_count, spawn_mission_objects, targets_remaining_count,
    type_collision_profile, MissionStartSlots,
};
use crate::mission_visuals::{
    draw_ordnance_visual_objects, OrdnanceVisualAssets, OrdnanceVisualObject,
};
use crate::{hud, input, mfd};
use cg_asset::{AssetSource, Vfs};
use cg_mission_build::compile_radar_objective_seeds;
use cg_core::{
    FlightInput, Keybinds, DEBRIEF_EXIT, DEBRIEF_PLAYBACK, DEBRIEF_RESTART, FIRE, MISSION_END,
};
use cg_render::text::measure_text;
use cg_render::{Frame, Terrain};
use cg_shell::Key;
use cg_shell::{FrameSource, InputState};
use std::path::Path;

mod bench;
mod cheats;
mod construction_parity;
mod determinism;
mod menus;
mod mission_ai;
mod multiplayer;
mod objectives;
mod render;
mod spawn;
mod sweep;

/// Regression digest of the visible indexed framebuffer plus the depth
/// lane left by the render passes. `indexed` is the output copy consumed
/// by the shell; `session.frame.depth` is the canonical same-resolution
/// depth buffer in the direct-render architecture.
fn session_frame_digest(session: &MissionSession, indexed: &[u8]) -> cg_harness::FrameDigest {
    cg_harness::digest_indexed_frame(
        session.frame.width,
        session.frame.height,
        indexed,
        &session.frame.depth,
    )
}

pub(crate) fn regression_asset_vfs() -> Option<Vfs> {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Cgold.pff");
    if !archive.exists() {
        eprintln!("skipping: {} not present", archive.display());
        return None;
    }
    Some(build_vfs(archive.to_str().unwrap()))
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

fn key_edge_input(key: Key) -> InputState {
    InputState {
        pressed: Vec::new(),
        events: vec![key],
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    }
}

fn pad_input(buttons: u64) -> InputState {
    InputState {
        gamepad: cg_shell::GamepadState {
            connected: true,
            buttons,
            button_events: buttons,
            ..Default::default()
        },
        ..empty_input()
    }
}

fn test_object(behavior: cg_core::object::Behavior) -> cg_core::Object {
    cg_core::Object {
        generation: 0,
        alive: true,
        behavior,
        unit: None,
        x: 0,
        z: 0,
        alt: 0,
        flags: 1,
        damage: 0,
        hull: 1,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: Default::default(),
    }
}

fn test_registration(
    type_index: u32,
    dead_type_index: Option<u32>,
) -> cg_core::sim::ObjectTypeRegistration {
    let collision = cg_core::sim::CollisionProfile::fallback(cg_core::object::Behavior::Structure);
    cg_core::sim::ObjectTypeRegistration {
        type_index,
        family: cg_mission::MoveFamily::Other,
        flags: 1,
        hit_points: 1,
        object_class: 0,
        dead: dead_type_index.map(|type_index| cg_core::sim::DeadTypeRegistration {
            type_index,
            family: cg_mission::MoveFamily::Other,
            flags: 1,
            hit_points: 1,
            collision,
        }),
        upper_extent: collision.upper_extent,
        collision,
        body_attachments: Vec::new(),
        turret_attachments: Vec::new(),
        gun_attachments: Vec::new(),
    }
}

fn test_player_object(hull: i64) -> cg_core::Object {
    cg_core::Object {
        generation: 0,
        alive: true,
        behavior: cg_core::object::Behavior::Helicopter,
        unit: None,
        x: 0,
        z: 0,
        alt: 0,
        flags: 1,
        damage: 0,
        hull,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: Default::default(),
    }
}

/// Run one deterministic interactive-session scenario and return the
/// deterministic sim digest, visible/depth frame digest, and maximum live
/// ordnance count observed during the run. When `combat` is true the
/// primary fire key remains held after a
/// short startup settle interval, exercising ordnance construction and
/// combat effects through the normal input mapper rather than by direct
/// object mutation.
fn mission_scenario_digest_with_renderer(
    mission_stem: &str,
    width: usize,
    height: usize,
    ticks: usize,
    combat: bool,
    renderer_mode: RendererMode,
) -> Option<(u64, cg_harness::FrameDigest, usize, usize)> {
    let mut vfs = regression_asset_vfs()?;
    let (mut session, _palette) =
        build_mission_session_sized(&mut vfs, mission_stem, width, height);
    session.renderer_mode = renderer_mode;
    let fire_key = combat
        .then(|| input::first_primary_key(&session.keybinds, FIRE))
        .flatten();
    let cannon_key = combat
        .then(|| input::first_primary_key(&session.keybinds, "select_cannon"))
        .flatten();
    let bay_key = combat
        .then(|| input::first_primary_key(&session.keybinds, "bay_doors"))
        .flatten();
    if combat {
        assert!(
            fire_key.is_some(),
            "default keybinds must expose a primary fire key"
        );
        assert!(
            cannon_key.is_some(),
            "default keybinds must expose direct cannon selection"
        );
        assert!(
            bay_key.is_some(),
            "default keybinds must expose bay-door actuation"
        );
    }
    let mut max_ordnance = 0usize;
    for tick in 0..ticks {
        let firing = combat && tick >= 30;
        let mut pressed = Vec::new();
        let mut events = Vec::new();
        if combat && tick == 0 {
            // Open the internal stores rail through the normal input
            // mapper early enough that rocket/missile fire later in the
            // scenario exercises the open-rail dispatch branch too.
            events.extend(bay_key);
        }
        if firing {
            pressed.extend(fire_key);
            // Directly select cannon once so the scenario does not
            // depend on the mission's initial hardpoint byte. Fire key
            // events accompany the held level: cannon consumes the
            // level, while rocket/missile classes consume the oracle
            // fire-quantum event count if cannon is absent from a
            // mission loadout.
            if tick == 30 {
                events.extend(cannon_key);
            }
            events.extend(fire_key);
        }
        let input = InputState {
            pressed,
            events,
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        };
        session.advance(&input);
        max_ordnance = max_ordnance.max(
            session
                .sim
                .objects
                .iter()
                .filter(|object| object.alive && object.behavior.is_ordnance())
                .count(),
        );
    }
    let mut indexed = vec![0u8; width * height];
    session.render(&mut indexed);
    let transparent_overlay_pixels = indexed
        .iter()
        .enumerate()
        .filter(|(flat_index, pixel_index)| {
            session.gpu_overlay_transparent(
                flat_index % width,
                flat_index / width,
                **pixel_index,
            )
        })
        .count();
    Some((
        session.sim.digest(),
        session_frame_digest(&session, &indexed),
        max_ordnance,
        transparent_overlay_pixels,
    ))
}
