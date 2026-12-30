use crate::mission_objects::{object_binding_matches_current_type, render_object_binding};
use crate::mission_setup::{
    atmosphere_names, load_mission, load_mission_and_terrain, spawn_mission_objects,
};
use crate::mission_setup::{build_mission_session, build_mission_session_sized, elev_scale};
use crate::mission_visuals::RenderTiming;
use cg_asset::AssetSource;
use cg_core::FlightInput;
use cg_harness::{write_png, write_ppm, write_rgb_png};
use cg_render::{
    cloud_plane_altitude, load_atmosphere, render_full, Camera, CloudLayer, Frame, RenderParams,
    SkyGradient,
};
use cg_shell::{FrameSource, InputState};
use std::path::Path;

/// Headless flight-path diagnostic: run the real mission spawn and report
/// rotor, collective, lift, altitude, and ground-contact state once per second.
pub(crate) fn debug_flight(assets: &mut dyn AssetSource, stem: &str) {
    let (mut session, _) = build_mission_session(assets, stem, 1);
    let Some(player_id) = session.sim.player else {
        println!("debug-flight: no player object");
        return;
    };
    for tick in 0..1800 {
        // Match the intended keyboard workflow: full collective for spool-up
        // and liftoff, then the 50% detent so the Vertical Stabilizer engages.
        let collective = if tick < 600 { 1023 } else { 511 };
        let input = cg_core::SimInputs {
            flight: FlightInput {
                collective,
                ..FlightInput::default()
            },
            trigger: false,
            ..cg_core::SimInputs::default()
        };
        session.step_simulation(&input);
        if tick % 60 == 0 || tick == 1799 {
            let Some(player) = session.sim.objects.get(player_id) else {
                break;
            };
            let terrain_h = session
                .terrain
                .direct_height_world(player.x as i32, player.z as i32)
                as i64;
            let contact = terrain_h - player.dynamics.gear_offset as i64;
            println!(
                "t={:4.1}s alt_rel={:8} vy={:8} rotor={:#010x} coll={:3}/{} lift={:8} agl={:8} flags={:#x}",
                tick as f32 / 60.0,
                player.alt - contact,
                player.vy,
                player.dynamics.rotor_out,
                player.dynamics.collective_eff,
                input.flight.collective,
                player.dynamics.lift_inst,
                player.dynamics.agl,
                player.flags,
            );
        }
    }
}

/// Headless asset diagnostic: report the mission-selected atmosphere files,
/// their archive bytes, and whether the image decoders accept them.
pub(crate) fn debug_assets(assets: &mut dyn AssetSource, stem: &str) {
    let mission = load_mission(assets, stem);
    let (cloud_name, sky_name) = atmosphere_names(mission.as_ref());
    println!("mission {stem}: cloud={cloud_name} sky={sky_name}");
    if let Ok(Some(pos_raw)) = assets.extract(&format!("{stem}.POS")) {
        if let Ok(items) = cg_mission::parse_pos(&pos_raw) {
            let placements: Vec<_> = items
                .iter()
                .filter_map(|item| match item {
                    cg_mission::PosItem::Placement(placement) => Some(*placement),
                    cg_mission::PosItem::Separator => None,
                })
                .collect();
            if !placements.is_empty() {
                let min_x = placements.iter().map(|placement| placement.x).min().unwrap();
                let max_x = placements.iter().map(|placement| placement.x).max().unwrap();
                let min_z = placements.iter().map(|placement| placement.z).min().unwrap();
                let max_z = placements.iter().map(|placement| placement.z).max().unwrap();
                let min_alt = placements.iter().map(|placement| placement.alt).min().unwrap();
                let max_alt = placements.iter().map(|placement| placement.alt).max().unwrap();
                println!("pos: {} placements x={min_x:#x}..{max_x:#x} z={min_z:#x}..{max_z:#x} alt={min_alt:#x}..{max_alt:#x}", placements.len());
                for placement in placements.iter().take(6) {
                    println!(
                        "  type={} x={:#x} z={:#x} alt={:#x} yaw={:#x}",
                        placement.type_index,
                        placement.x,
                        placement.z,
                        placement.alt,
                        placement.yaw
                    );
                }
            }
        }
    }
    for (label, name) in [("cloud", cloud_name.as_str()), ("sky", sky_name.as_str())] {
        match assets.extract(name) {
            Ok(Some(raw)) => {
                let magic: Vec<String> = raw
                    .iter()
                    .take(4)
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                println!(
                    "{label} {name}: {} bytes, magic {}",
                    raw.len(),
                    magic.join(" ")
                );
                match cg_asset::decode_lzp1(&raw) {
                    Ok(img) => println!(
                        "  LZP1 {}x{} first={:?}",
                        img.width,
                        img.height,
                        &img.pixels[..img.pixels.len().min(8)]
                    ),
                    Err(e) => println!("  LZP1 decode: {e}"),
                }
                match cg_asset::decode_pcx(&raw) {
                    Ok(img) => {
                        let strip: Vec<u8> = (0..img.height.min(8))
                            .map(|row_index| img.pixels[row_index * img.width])
                            .collect();
                        println!(
                            "  PCX {}x{} first-column={strip:?} pixels={:?}",
                            img.width, img.height, img.pixels
                        );
                    }
                    Err(e) => println!("  PCX decode: {e}"),
                }
            }
            Ok(None) => println!("{label} {name}: absent from asset stack"),
            Err(e) => println!("{label} {name}: extract error {e}"),
        }
    }
}

/// Render the GPU world for one real mission scene without a window. This
/// validation command intentionally excludes the CPU cockpit overlay so
/// terrain/object color and occlusion can be inspected directly.
pub(crate) fn debug_gpu_frame(
    assets: &mut dyn AssetSource,
    stem: &str,
    width: usize,
    height: usize,
    ticks: usize,
    out: &str,
    camera_mode: Option<u8>,
    camera_yaw: Option<u32>,
    camera_pitch: Option<i32>,
    weather_mode: Option<i32>,
) -> Result<(), String> {
    let (mut session, palette) = build_mission_session_sized(assets, stem, width, height);
    if let Some(mode) = weather_mode {
        session.weather.set_mode(mode);
    }
    if ticks > 1 {
        session.collective = 1023;
        for _ in 1..ticks {
            session.step_simulation(&cg_core::SimInputs {
                flight: cg_core::FlightInput {
                    collective: session.collective,
                    ..cg_core::FlightInput::default()
                },
                ..cg_core::SimInputs::default()
            });
            session.handle_effects();
        }
    }
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    session.advance(&input);
    if let Some(mode) = camera_mode {
        session.camera_system.select_mode(mode);
    }
    if let Some(yaw) = camera_yaw {
        session.cam.angle = yaw;
        session.view.yaw = yaw;
    }
    if let Some(pitch) = camera_pitch {
        session.view.pitch = pitch;
    }
    if weather_mode.is_some() {
        let weather_viewport = session.world_viewport_rect();
        let weather_optical_height = session.optical_aperture_height(weather_viewport.h);
        let weather_cam = crate::mission_gpu::scene::gpu_celestial_poly_camera(
            &session,
            weather_viewport.y,
            weather_optical_height,
        );
        session
            .weather
            .advance_visibility(&weather_cam, &mut session.weather_visual_rng);
    }
    let scene = session.extract_gpu_scene();
    let world_viewport = session.world_viewport_rect();
    let optical_height = session.optical_aperture_height(world_viewport.h);
    let aperture_offset = crate::mission_gpu::projection::aperture_center_offset_ndc(
        world_viewport.h,
        optical_height,
    );
    let rgba = crate::mission_gpu::render_scene_offscreen_viewport(
        width as u32,
        height as u32,
        &session.terrain,
        &scene,
        session.clouds.as_ref(),
        palette.as_ref(),
        cg_shell::GpuWorldViewport {
            x: world_viewport.x as u32,
            y: world_viewport.y as u32,
            width: world_viewport.w as u32,
            height: world_viewport.h as u32,
            surface_width: width as u32,
            surface_height: height as u32,
            source_x: world_viewport.x,
            source_y: world_viewport.y,
            source_width: world_viewport.w,
            source_height: world_viewport.h,
        },
        aperture_offset,
    )?;
    let mut rgb = Vec::with_capacity(width * height * 3);
    for pixel in rgba.chunks_exact(4) {
        rgb.extend_from_slice(&pixel[..3]);
    }
    write_rgb_png(Path::new(out), &rgb, width, height)
        .map_err(|error| format!("failed to write {out}: {error}"))?;
    let triangles: usize = scene.objects.iter().map(|part| part.model.triangles.len()).sum();
    let pixel = |pixel_x: usize, pixel_y: usize| {
        let offset = (pixel_y * width + pixel_x) * 4;
        [
            rgba[offset],
            rgba[offset + 1],
            rgba[offset + 2],
            rgba[offset + 3],
        ]
    };
    println!(
        "debug-gpu-frame pixels: top={:?} upper={:?} center={:?}",
        pixel(width / 2, 0),
        pixel(width / 2, height / 4),
        pixel(width / 2, height / 2),
    );
    let ordnance_names: Vec<&str> = scene
        .objects
        .iter()
        .map(|part| part.model.name.as_str())
        .filter(|name| {
            matches!(
                *name,
                "ROCK_H"
                    | "ROCK_L"
                    | "BULLET"
                    | "TRA_H"
                    | "FLARE"
                    | "AIRBOOM"
                    | "DIRTBOOM"
                    | "DUST"
                    | "FLAMES"
                    | "DEB01"
                    | "EMB01"
                    | "WETU"
                    | "NUKE2"
                    | "SPARKS"
                    | "SMOKE"
            )
        })
        .collect();
    let weather_parts = scene
        .objects
        .iter()
        .filter(|part| part.model.name.starts_with("gpu-weather-"))
        .count();
    println!(
        "debug-gpu-frame {stem}: {}x{} ticks={} objects={} triangles={} sky={} {:?} fog={} {:?} ordnance={:?} weather_parts={} weather_mode={} active_particles={} -> {out}",
        width,
        height,
        ticks,
        scene.objects.len(),
        triangles,
        scene.sky_color_index,
        palette[scene.sky_color_index as usize],
        scene.fog_color_index,
        palette[scene.fog_color_index as usize],
        ordnance_names,
        weather_parts,
        session.weather.mode(),
        session.weather.active_count(),
    );
    println!(
        "debug-gpu-frame altitude: camera={} cloud={:?}",
        scene.camera_alt,
        session.clouds.as_ref().map(|clouds| clouds.altitude),
    );
    if let Some(clouds) = session.clouds.as_ref() {
        let coverage: Vec<String> = clouds
            .mips
            .iter()
            .enumerate()
            .map(|(mip, texels)| {
                let filled = texels.iter().filter(|&&texel| texel != 32).count();
                let sum: u32 = texels.iter().map(|&texel| texel as u32).sum();
                let max_delta = texels
                    .iter()
                    .map(|&texel| (texel as i32 - 32).unsigned_abs())
                    .max()
                    .unwrap_or(0);
                format!(
                    "{mip}:{filled}/{}({:.1}%) avg={:.1} maxd={}",
                    texels.len(),
                    filled as f32 * 100.0 / texels.len().max(1) as f32,
                    sum as f32 / texels.len().max(1) as f32,
                    max_delta,
                )
            })
            .collect();
        println!(
            "debug-gpu-frame clouds: size={} mips={} coverage={}",
            clouds.size,
            clouds.mips.len(),
            coverage.join(" ")
        );
    }
    for ordnance in session
        .sim
        .objects
        .iter()
        .filter(|object| object.alive && object.behavior.is_ordnance())
    {
        let delta_x = cg_render::object_delta32(ordnance.x - scene.camera_x);
        let delta_z = cg_render::object_delta32(ordnance.z - scene.camera_z);
        let sin_yaw = cg_render::voxel_sin(scene.yaw);
        let cos_yaw = cg_render::voxel_cos(scene.yaw);
        let forward_offset = (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30;
        let right_offset = ((delta_x * cos_yaw) - (delta_z * sin_yaw)) >> 30;
        println!(
            "debug-gpu-frame ordnance-object: {:?} age={} forward={} right={} alt_delta={} pitch={:#x} yaw={:#x}",
            ordnance.behavior,
            ordnance.age,
            forward_offset,
            right_offset,
            ordnance.alt - scene.camera_alt,
            ordnance.pitch,
            ordnance.yaw,
        );
    }
    Ok(())
}

/// Render exactly one interactive-session frame headlessly. Unlike `render`,
/// this uses the same camera, direct-roll projection, object pass, and HUD
/// path as the windowed mission, so it reproduces interactive rendering bugs.
pub(crate) fn debug_frame(
    assets: &mut dyn AssetSource,
    stem: &str,
    mult: usize,
    out: &str,
    ticks: usize,
) {
    let (width, height) = crate::cli_config::cli_resolution_override()
        .unwrap_or((320 * mult, 200 * mult));
    let (mut session, palette) = if (width, height) == (320 * mult, 200 * mult) {
        build_mission_session(assets, stem, mult)
    } else {
        build_mission_session_sized(assets, stem, width, height)
    };
    let mut indexed = vec![0u8; width * height];
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    if ticks > 1 {
        session.collective = 1023;
        for _ in 1..ticks {
            // debug-frame compresses hundreds of 60 Hz mission ticks into a
            // few milliseconds of wall-clock time. A rodio sink that is still
            // playing in real time therefore cannot serve as a mission-clock
            // mixer scan here; use each sample's decoded duration fallback on
            // the simulation timeline instead.
            if let Some(triggers) = session.sim.triggers.as_mut() {
                triggers.clear_trigger_voice_host_report();
            }
            session.step_simulation(&cg_core::SimInputs {
                flight: FlightInput {
                    collective: session.collective,
                    ..FlightInput::default()
                },
                ..cg_core::SimInputs::default()
            });
            session.handle_effects();
        }
    }
    // `--debrief` is a validation hook for the oracle boxed debrief page:
    // latch a player-down terminal cause and run the death sequencer's
    // time/AGL gates to completion so the rendered frame carries the `>STAT`
    // panel and MDOA banner exactly as after a crash. `--debrief-pilot`
    // overrides the empty direct-launch pilot name.
    if crate::cli_config::cli_debrief() {
        session
            .end_flow
            .observe_terminal(crate::mission_end::MissionEndKind::PlayerDown, 0);
        for tick in 1..=512i64 {
            session.end_flow.advance(false, false, false, false, tick, 0);
        }
        if let Some(name) = crate::cli_config::cli_debrief_pilot() {
            session.pilot_name = name;
        }
    }
    let render_repeats = 1;
    session.advance(&input);
    let mut render_timing = RenderTiming::default();
    session.render(&mut indexed);
    render_timing.add_assign(session.last_render_timing);
    println!(
        "debug-frame render us: total={:.1} terrain={:.1} setup_sky={:.1} march={:.1} cloud={:.1} objects={:.1} ordnance={:.1} rotate_crop={:.1} whiteout={:.1} cockpit_hud={:.1} sensor_copy={:.1} cockpit_art={:.1} mfd_pages={:.1} output_copy={:.1} repeats={}",
        RenderTiming::scaled_micros(render_timing.total, render_repeats),
        RenderTiming::scaled_micros(render_timing.terrain, render_repeats),
        RenderTiming::scaled_micros(render_timing.terrain_setup_sky, render_repeats),
        RenderTiming::scaled_micros(render_timing.terrain_march, render_repeats),
        RenderTiming::scaled_micros(render_timing.cloud_plane, render_repeats),
        RenderTiming::scaled_micros(render_timing.objects, render_repeats),
        RenderTiming::scaled_micros(render_timing.ordnance_effects, render_repeats),
        RenderTiming::scaled_micros(render_timing.rotate_crop, render_repeats),
        RenderTiming::scaled_micros(render_timing.whiteout, render_repeats),
        RenderTiming::scaled_micros(render_timing.cockpit_hud, render_repeats),
        RenderTiming::scaled_micros(render_timing.sensor_copy, render_repeats),
        RenderTiming::scaled_micros(render_timing.cockpit_art, render_repeats),
        RenderTiming::scaled_micros(render_timing.mfd_pages, render_repeats),
        RenderTiming::scaled_micros(render_timing.output_copy, render_repeats),
        render_repeats,
    );
    let checksum = indexed.iter().fold(0x811c9dc5u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    println!("debug-frame checksum: {checksum:08x}");
    println!(
        "debug-frame pixels: top={} horizon={} bottom={} sky_rows={:?}",
        indexed[0],
        indexed[width * (height / 2)],
        indexed[width * height - 1],
        session
            .sky
            .as_ref()
            .map(|sky| &sky.rows[..sky.rows.len().min(24)]),
    );
    let projectile_count = session
        .sim
        .objects
        .iter()
        .filter(|object| object.alive && object.behavior.is_ordnance())
        .count();
    println!("debug-frame ordnance: {projectile_count}");
    for effect in session
        .sim
        .objects
        .iter()
        .filter(|object| {
            object.alive && object.behavior == cg_core::object::Behavior::Effect
        })
        .take(8)
    {
        println!(
            "  effect kind={:?} x={:#x} z={:#x} alt={:#x} age={}",
            cg_core::weapons::EffectKind::from_object_flags(effect.flags),
            effect.x,
            effect.z,
            effect.alt,
            effect.age,
        );
    }
    if let Some(target_id) = session.sim.current_target {
        if let Some(target) = session.sim.objects.get(target_id) {
            println!(
                "debug-frame target: slot={} x={:#x} z={:#x} alt={:#x} flags={:#x}",
                target_id.index, target.x, target.z, target.alt, target.flags
            );
        }
    } else {
        println!("debug-frame target: none");
    }
    if let Some(player) = session
        .sim
        .player
        .and_then(|object_id| session.sim.objects.get(object_id))
    {
        let frame_width = session.frame.width as i64;
        let frame_height = session.frame.height as i64;
        let cos_yaw = cg_render::voxel_cos(player.yaw) as i64;
        let sin_yaw = cg_render::voxel_sin(player.yaw) as i64;
        for ordnance in session
            .sim
            .objects
            .iter()
            .filter(|object| object.alive && object.behavior.is_ordnance())
            .take(5)
        {
            let delta_x = ordnance.x - player.x;
            let delta_y = ordnance.alt - player.alt;
            let delta_z = ordnance.z - player.z;
            let lateral = (delta_x * cos_yaw - delta_z * sin_yaw) >> 30;
            let forward = (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30;
            let projection_horizon = frame_height / 2
                + (session.cam.horizon as i64 - session.frame.height as i64 / 2);
            // Legacy 200-row reference vertical focal (2H/3 = 133) scaled to
            // the live frame height - the same quantity the removed
            // RenderParams::height_scale field carried.
            let vertical_scale = (2 * 200 / 3) * session.frame.height as i64 / 200;
            let screen = if forward >= 4096 {
                format!(
                    "screen=({},{})",
                    ((lateral * frame_width / forward) + frame_width / 2) as i32,
                    (projection_horizon - (delta_y * vertical_scale / forward)) as i32
                )
            } else {
                "screen=behind".to_string()
            };
            println!(
                "  ordnance x={:#x} z={:#x} alt={:#x} vx={} vy={} vz={} ttl={} rel=({}, {}, {}) {}",
                ordnance.x,
                ordnance.z,
                ordnance.alt,
                ordnance.vx,
                ordnance.vy,
                ordnance.vz,
                if ordnance.behavior == cg_core::object::Behavior::Bullet {
                    300 - ordnance.age
                } else {
                    900 - ordnance.age
                },
                lateral,
                delta_y,
                forward,
                screen
            );
        }
    }
    if let Some(player) = session
        .sim
        .player
        .and_then(|id| session.sim.objects.get(id))
    {
        println!(
            "debug-frame state: tick={} x={:#x} z={:#x} alt={:#x} yaw={:#x} vy={} agl={:#x} rotor={:#x} coll_eff={:#x} cam_alt={} terrain={:#x}",
            ticks,
            player.x,
            player.z,
            player.alt,
            player.yaw,
            player.vy,
            player.dynamics.agl,
            player.dynamics.rotor_out,
            player.dynamics.collective_eff,
            session.cam.alt,
            session.terrain.direct_height_world(player.x as i32, player.z as i32),
        );
        let cos_yaw = cg_render::voxel_cos(player.yaw);
        let sin_yaw = cg_render::voxel_sin(player.yaw);
        let mut nearby = Vec::new();
        for binding in &session.object_models {
            let Some(nearby_object) = session.sim.objects.get(binding.id) else {
                continue;
            };
            let delta_x = cg_render::object_delta32(nearby_object.x - player.x);
            let delta_z = cg_render::object_delta32(nearby_object.z - player.z);
            let right_offset = (delta_x * cos_yaw - delta_z * sin_yaw) >> 30;
            let forward_offset = (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30;
            let max_extent = binding
                .parts
                .iter()
                .flat_map(|part| part.model.vertices.iter())
                .flat_map(|vertex| [vertex.x.abs(), vertex.y.abs(), vertex.z.abs()])
                .max()
                .unwrap_or(0);
            let model_name = binding
                .parts
                .first()
                .map(|part| part.model.name.clone())
                .unwrap_or_else(|| "<empty>".to_string());
            let name = format!("{}/{}", binding.display_name, model_name);
            nearby.push((
                forward_offset.abs(),
                name,
                nearby_object.x,
                nearby_object.z,
                nearby_object.alt,
                right_offset,
                forward_offset,
                max_extent,
                nearby_object.pitch,
                nearby_object.roll,
                nearby_object.yaw,
                nearby_object.dynamics.rotor_moving,
                nearby_object.dynamics.rotor_angle,
            ));
        }
        nearby.sort_by_key(|item| item.0);
        for (
            _distance,
            name,
            world_x,
            world_z,
            altitude,
            right_offset,
            forward_offset,
            extent,
            pitch,
            roll,
            yaw,
            rotor_moving,
            rotor_angle,
        ) in nearby.iter().take(12)
        {
            let ground = session
                .terrain
                .direct_height_world(*world_x as i32, *world_z as i32);
            println!("  obj {name:24} x={world_x:#x} z={world_z:#x} alt={altitude:#x} ground={ground:#x} alt-ground={:#x} right={right_offset} fwd={forward_offset} extent={extent} pitch={pitch:#x} roll={roll:#x} yaw={yaw:#x} rotor moving={rotor_moving} angle={rotor_angle:#x}", altitude - ground as i64);
        }
    }
    let out_path = Path::new(out);
    if out_path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
    {
        write_png(out_path, &indexed, width, height, &palette).expect("write debug frame");
    } else {
        write_ppm(out_path, &indexed, width, height, &palette).expect("write debug frame");
    }
    println!("wrote {out}");
}

/// Legacy batch validation renderer: eight fixed-size headless frames
/// sweeping the camera yaw from the mission start position, written as
/// `frameNNN.ppm` under `out_dir`. Unlike `debug_frame` this predates the
/// interactive session path and uses its own camera/projection setup.
pub(crate) fn render_frames(assets: &mut dyn AssetSource, stem: &str, out_dir: &str) {
    let (terrain, palette, mission) =
        load_mission_and_terrain(assets, stem).expect("terrain must load from asset stack");
    let scale = elev_scale(terrain.scale_bits() as i32);
    println!("terrain loaded: {}x{}", terrain.size, terrain.size);

    let mut sim = cg_core::Sim::new();
    let (object_models, _dead_templates, startpos) =
        spawn_mission_objects(assets, stem, mission.as_ref(), &mut sim, &terrain, &palette);
    println!(
        "mission objects: {} model binding(s), startpos={}",
        object_models.len(),
        !startpos.is_empty()
    );

    std::fs::create_dir_all(out_dir).expect("output dir");

    let width = 320;
    let height = 200;
    let frames = 8;
    let (cloud_name, sky_name) = atmosphere_names(mission.as_ref());
    let atmo = load_atmosphere(assets, &cloud_name, &sky_name, &palette);
    let cloud_alt = mission
        .as_ref()
        .map(|m| {
            // Oracle exact conversion, consumed directly in world units by
            // the shared-unit cloud plane: object units are
            // (cloud feet - lowest elevation feet) * 87_381.
            cloud_plane_altitude(m.header.cloud_layer_feet, m.header.lowest_elevation)
        })
        .unwrap_or(300 * 87_381);
    let (sky, clouds) = atmo
        .as_ref()
        .map(|a| {
            (
                SkyGradient::from_strip(a.sky_strip_height, &a.sky_strip, height),
                CloudLayer::new(
                    a.cloud_size,
                    cloud_alt,
                    &a.cloud_texels,
                    a.cloud_dark_inversion,
                    a.shade_table.clone(),
                ),
            )
        })
        .unzip();

    let (base_x, base_z, base_alt, base_yaw) =
        startpos
            .first()
            .unwrap_or((512i64 << 19, 900i64 << 19, (90 * scale) as i64, 0));
    // STARTPOS is a ground placement; put the validation camera a little
    // above it so the first frame is a cockpit-height view rather than a
    // terrain-interior probe.
    let camera_alt_world = base_alt + 8 * scale;

    for frame_index in 0..frames {
        let mut frame = Frame::new(width, height);
        let cam = Camera {
            x: base_x,
            z: base_z,
            alt: camera_alt_world,
            angle: base_yaw.wrapping_add((frame_index as u32).wrapping_mul(1 << 29)),
            roll: 0,
            horizon: 90,
        };
        let debug_params = RenderParams::default();
        render_full(
            &mut frame,
            &terrain,
            &cam,
            &debug_params,
            sky.as_ref(),
            clouds.as_ref(),
        );
        let object_fog = clouds
            .as_ref()
            .map(|clouds| (clouds.shade_table.as_slice(), debug_params.object_fog_distance_cells));
        let (projection_kx, projection_ky) =
            cg_render::poly::projection_coefficients(width as i64, height as i64);
        let poly_camera = cg_render::poly::PolyCamera {
            x: base_x,
            y: camera_alt_world,
            z: base_z,
            yaw: cam.angle,
            object_lighting: None,
            kx: projection_kx,
            ky: projection_ky,
            center_x8: width as i64 * 128,
            center_y8: (cam.horizon as i64) << 8,
            shear_pivot_y8: height as i64 * 128,
            depth_scale: cg_render::object_depth_scale_normalized(
                width as i64,
                height as i64,
                1,
                4,
                0,
            ),
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        };
        // Oracle object ordering: far-to-near by camera-space forward depth.
        let cos_yaw = cg_render::voxel_cos(cam.angle);
        let sin_yaw = cg_render::voxel_sin(cam.angle);
        let mut draw_order: Vec<(i64, usize)> = Vec::new();
        for (index, binding) in object_models.iter().enumerate() {
            let Some(scene_object) = sim.objects.get(binding.id) else {
                continue;
            };
            if !scene_object.alive || !object_binding_matches_current_type(&sim, binding) {
                continue;
            }
            let delta_x = cg_render::object_delta32(scene_object.x - poly_camera.x);
            let delta_z = cg_render::object_delta32(scene_object.z - poly_camera.z);
            // Oracle visibility depth is `-dz*cos(yaw) - dx*sin(yaw)`.
            draw_order.push((
                (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30,
                index,
            ));
        }
        draw_order.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
        for &(_, index) in &draw_order {
            let binding = &object_models[index];
            let Some(scene_object) = sim.objects.get(binding.id) else {
                continue;
            };
            render_object_binding(
                &mut frame,
                binding,
                scene_object,
                sim.structure_animation_frame(binding.id),
                &poly_camera,
                sim.tick,
                sim.wind.strength,
                object_fog,
                sim.ground_ai_state(binding.id),
                sim.aircraft_ai_state(binding.id),
                sim.player_slots
                    .iter()
                    .any(|lane| lane.object == Some(binding.id) && lane.efams),
                2048,
                64524,
                crate::mission_objects::ObjectRangeScale::STOCK,
            );
        }
        if let Some(clouds) = clouds.as_ref() {
            clouds.apply_whiteout(&mut frame.pixels, camera_alt_world, false);
        }
        let frame_path = format!("{out_dir}/frame{frame_index:03}.ppm");
        write_ppm(Path::new(&frame_path), &frame.pixels, width, height, &palette)
            .expect("write frame");
        println!("wrote {frame_path}");
    }
}

/// Dump the pre-tick-1 (tick-0) active object table for a mission in the exact
/// slot-by-slot schema produced by the maintainer oracle capture tooling (`tick0_active.json`),
/// enabling instant offline spawn-count and placement parity diffs across all 2,048 slots.
pub(crate) fn dump_tick0(assets: &mut dyn AssetSource, stem: &str, out_path: &str) {
    let (session, _palette) = build_mission_session(assets, stem, 1);
    let mut rows = Vec::new();
    for (slot, object) in session.sim.objects.iter_indexed() {
        let active = (object.flags & cg_core::object_flags::FLAGS_BYTE) as u8;
        if active == 0 {
            continue;
        }
        rows.push(format!(
            "    {{\"slot\":{slot},\"active\":{active},\"behavior\":\"{:?}\",\"x\":{},\"z\":{},\"altitude\":{},\"yaw\":{},\"hit_points\":{}}}",
            object.behavior,
            object.x as i32,
            object.z as i32,
            object.alt as i32,
            object.yaw as i32,
            object.hull as i32,
        ));
    }
    let json = format!(
        "{{\n  \"mission\": \"{}\",\n  \"tick\": {},\n  \"rng\": {},\n  \"active_count\": {},\n  \"objects\": [\n{}\n  ]\n}}\n",
        stem.to_ascii_uppercase(),
        session.sim.tick,
        session.sim.wind.rng,
        rows.len(),
        rows.join(",\n"),
    );
    let path = Path::new(out_path);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).expect("create tick0 output dir");
    }
    std::fs::write(path, json).expect("write tick0 dump");
    println!(
        "wrote tick0 dump ({} active objects) -> {out_path}",
        rows.len()
    );
}

/// Emit canonical software-mixer configuration facts for `--lane audio`
/// validation against the stock 22050 Hz stereo s16le oracle capture.
pub(crate) fn dump_audio_probe(out_path: &str) {
    let quality_shift = crate::audio::ORACLE_MIXER_QUALITY_SHIFT;
    let base_rate = crate::audio::ORACLE_MIXER_OUTPUT_RATE;
    let output_rate_hz = base_rate.checked_shr(quality_shift).unwrap_or(22050);
    let stock_format_match = output_rate_hz == 22050 && quality_shift == 1;
    let json = format!(
        "{{\n  \"schema\": \"comanche-gold-rust-audio-probe-v1\",\n  \"quality_shift\": {quality_shift},\n  \"base_rate_hz\": {base_rate},\n  \"output_rate_hz\": {output_rate_hz},\n  \"stock_expected_rate_hz\": 22050,\n  \"stock_expected_quality_shift\": 1,\n  \"stock_format_match\": {stock_format_match}\n}}\n"
    );
    let path = Path::new(out_path);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).expect("create audio probe output dir");
    }
    std::fs::write(path, json).expect("write audio probe");
    println!("wrote audio probe (rate={output_rate_hz}Hz shift={quality_shift}) -> {out_path}");
}
