use super::*;

#[test]
fn bench_render_adaptive_overscan_1280x800() {
    // Opt-in software-renderer benchmark: render cost at the reference
    // large viewport across the roll range. Before adaptive overscan the
    // source frame was always the roll-clamp worst case (1.8W+8 × 2H);
    // the roll-clamp measurement here reproduces that cost, so the
    // level-flight and worst-case rows bracket the before/after.
    let archive = [
        "../../../game/install/Cgold.pff",
        "../../game/install/Cgold.pff",
    ]
    .iter()
    .map(Path::new)
    .find(|candidate| candidate.exists())
    .map(|candidate| candidate.to_path_buf());
    let Some(archive) = archive else {
        eprintln!("skipping: CGOLD.PFF not present");
        return;
    };
    let mut vfs = build_vfs(archive.to_str().unwrap());
    let (mut session, _palette) = build_mission_session(&mut vfs, "C1M1", 4);
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    for _ in 0..30 {
        session.advance(&input);
    }
    let mut indexed = vec![0u8; 1280 * 800];
    session.render(&mut indexed);
    let reps = 20;
    let mut report = String::new();
    for &roll in &[0u32, 0x1100_0000, 0x2200_0000] {
        session.view.roll = roll as i32;
        session.render(&mut indexed);
        let start = std::time::Instant::now();
        for _ in 0..reps {
            session.render(&mut indexed);
        }
        let seconds_per_render = start.elapsed().as_secs_f64() / reps as f64;
        let timing = session.last_render_timing;
        report.push_str(&format!(
                "roll={roll:#010x} {:.2}ms {:.1}fps src={}x{} terrain={:.2}ms march={:.2}ms rotate={:.2}ms | ",
                seconds_per_render * 1000.0,
                1.0 / seconds_per_render,
                session.frame.width,
                session.frame.height,
                timing.terrain.as_secs_f64() * 1000.0,
                timing.terrain_march.as_secs_f64() * 1000.0,
                timing.rotate_crop.as_secs_f64() * 1000.0,
            ));
    }
    eprintln!("bench 1280x800: {report}");
}

fn presentation_benchmark_session(
    width: usize,
    height: usize,
    ticks: usize,
) -> Option<MissionSession> {
    let mut vfs = regression_asset_vfs()?;
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M4", width, height);
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    for _ in 0..ticks {
        session.advance(&input);
    }
    Some(session)
}

fn configure_valid_tads_target(session: &mut MissionSession) {
    session.rotor_instrument_ticks = 0;
    let Some(player_id) = session.sim.player else {
        panic!("presentation benchmark requires a player");
    };
    let player = session
        .sim
        .objects
        .get(player_id)
        .cloned()
        .expect("player object");
    let player_upper = session
        .player_model
        .as_ref()
        .and_then(|player_model| player_model.body_model())
        .map(|part| type_collision_profile(part).upper_extent)
        .unwrap_or(0);
    let los_clear = |session: &MissionSession, target_id, target: &cg_core::Object| {
        let target_upper = session
            .object_models
            .iter()
            .find(|binding| binding.id == target_id)
            .map(|binding| binding.upper_extent)
            .unwrap_or(0);
        mfd::oracle_line_of_sight_clear(
            &session.terrain,
            player.x,
            player.alt + player_upper,
            player.z,
            target.x,
            target.alt + target_upper,
            target.z,
        )
    };
    let mut chosen = session.object_models.iter().find_map(|binding| {
        if binding.id == player_id {
            return None;
        }
        let target = session.sim.objects.get(binding.id)?;
        (target.alive && los_clear(session, binding.id, target)).then_some(binding.id)
    });
    if chosen.is_none() {
        // Some stock missions have no initially visible structure from the
        // spawn cockpit. The performance fixture may move one bound object;
        // exactness evidence remains the separate unmodified stock scenarios.
        if let Some(id) = session
            .object_models
            .iter()
            .find(|binding| binding.id != player_id)
            .map(|binding| binding.id)
        {
            if let Some(target) = session.sim.objects.get_mut(id) {
                target.x = player.x;
                target.z = player.z + 0x20_0000;
                target.alt = player.alt;
                target.alive = true;
            }
            chosen = Some(id);
        }
    }
    let chosen = chosen.expect("a non-player render binding exists");
    let target = session
        .sim
        .objects
        .get(chosen)
        .expect("chosen TADS target object");
    assert!(
        los_clear(session, chosen, target),
        "presentation benchmark TADS target must select the TADS page variant"
    );
    session.sim.current_target = Some(chosen);
}

fn configure_dynamic_dead_binding(session: &mut MissionSession) {
    let Some(dead_type) = session.dead_object_templates.keys().min().copied() else {
        panic!("C1M4 replacement templates are required");
    };
    let player_position = session
        .sim
        .player
        .and_then(|id| session.sim.objects.get(id))
        .map(|player| (player.x, player.z, player.alt))
        .unwrap_or((0, 0, 0));
    let mut object = test_object(cg_core::object::Behavior::Structure);
    object.x = player_position.0 + 0x20_0000;
    object.z = player_position.1;
    object.alt = player_position.2;
    let id = session.sim.objects.spawn(object);
    session
        .sim
        .register_object_type(id, test_registration(dead_type, None));
    session.sync_dynamic_object_render_bindings();
    assert!(
        session
            .object_models
            .iter()
            .any(|binding| binding.id == id && binding.type_index == dead_type),
        "dynamic replacement binding is present for the render fixture"
    );
}

fn measure_presentation_case(
    label: &str,
    width: usize,
    height: usize,
    ticks: usize,
    configure: impl FnOnce(&mut MissionSession),
) {
    let Some(mut session) = presentation_benchmark_session(width, height, ticks) else {
        return;
    };
    configure(&mut session);
    let mut indexed = vec![0u8; width * height];
    session.render(&mut indexed);
    let reps = 8;
    let start = std::time::Instant::now();
    for _ in 0..reps {
        session.render(&mut indexed);
    }
    let seconds_per_render = start.elapsed().as_secs_f64() / reps as f64;
    let timing = session.last_render_timing;
    let checksum = indexed.iter().fold(0x811c9dc5u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    eprintln!(
        "bench presentation {label} {width}x{height}: {:.2}ms {:.1}fps checksum={checksum:08x} mode={} total={:.2}ms terrain={:.2} objects={:.2} cockpit_hud={:.2} sensor_copy={:.2} cockpit_art={:.2} mfd_pages={:.2} output_copy={:.2}",
        seconds_per_render * 1000.0,
        1.0 / seconds_per_render,
        session.camera_system.mode(),
        timing.total.as_secs_f64() * 1000.0,
        timing.terrain.as_secs_f64() * 1000.0,
        timing.objects.as_secs_f64() * 1000.0,
        timing.cockpit_hud.as_secs_f64() * 1000.0,
        timing.sensor_copy.as_secs_f64() * 1000.0,
        timing.cockpit_art.as_secs_f64() * 1000.0,
        timing.mfd_pages.as_secs_f64() * 1000.0,
        timing.output_copy.as_secs_f64() * 1000.0,
    );
}

fn presentation_lookup_and_copy_microbench(session: &MissionSession) {
    let object_models = std::hint::black_box(&session.object_models);
    let occupied_slots: Vec<u32> = session
        .sim
        .objects
        .iter_indexed()
        .map(|(index, _)| index)
        .collect();
    let occupied_slots = std::hint::black_box(&occupied_slots);
    let reps = 2000;
    let mut probe = 0usize;
    let linear_start = std::time::Instant::now();
    for _ in 0..reps {
        let mut accumulator = 0usize;
        // The production consumers are the moving-map and radar object scans,
        // so measure two independent scans over occupied slots per frame.
        for _ in 0..2 {
            for &slot in occupied_slots {
                accumulator ^= object_models
                    .iter()
                    .find(|binding| binding.id.index == slot)
                    .map(|binding| binding.type_index as usize)
                    .unwrap_or(0);
            }
        }
        probe = probe.wrapping_add(accumulator);
    }
    let linear_per = linear_start.elapsed().as_secs_f64() / reps as f64;
    let indexed_start = std::time::Instant::now();
    for _ in 0..reps {
        let lookup = first_object_binding_indices_by_slot(object_models);
        let mut accumulator = 0usize;
        for _ in 0..2 {
            for &slot in occupied_slots {
                accumulator ^= first_object_binding_for_slot(object_models, &lookup, slot)
                    .map(|binding| binding.type_index as usize)
                    .unwrap_or(0);
            }
        }
        probe = probe.wrapping_add(accumulator);
    }
    let indexed_per = indexed_start.elapsed().as_secs_f64() / reps as f64;
    std::hint::black_box(probe);

    let buffer_len = 1900 * 1200;
    let source = vec![0x5au8; buffer_len];
    let copy_reps = 200;
    let mut copy_probe = 0usize;
    let clone_start = std::time::Instant::now();
    for _ in 0..copy_reps {
        let copied = std::hint::black_box(source.clone());
        copy_probe = copy_probe.wrapping_add(copied[buffer_len / 2] as usize);
    }
    let clone_per = clone_start.elapsed().as_secs_f64() / copy_reps as f64;
    let mut scratch = Vec::with_capacity(buffer_len);
    let scratch_start = std::time::Instant::now();
    for _ in 0..copy_reps {
        scratch.clear();
        scratch.extend_from_slice(std::hint::black_box(&source));
        copy_probe = copy_probe.wrapping_add(scratch[buffer_len / 2] as usize);
    }
    std::hint::black_box(copy_probe);
    let scratch_per = scratch_start.elapsed().as_secs_f64() / copy_reps as f64;
    eprintln!(
        "bench presentation primitives: lookup_linear={:.2}us/frame lookup_indexed={:.2}us/frame sensor_clone={:.2}us sensor_scratch_copy={:.2}us",
        linear_per * 1e6,
        indexed_per * 1e6,
        clone_per * 1e6,
        scratch_per * 1e6,
    );
}

#[test]
#[ignore = "expensive opt-in renderer benchmark matrix"]
fn bench_render_presentation_matrix() {
    let Some(reference) = presentation_benchmark_session(1280, 800, 30) else {
        eprintln!("skipping: CGOLD.PFF not present");
        return;
    };
    presentation_lookup_and_copy_microbench(&reference);
    drop(reference);

    for (width, height) in [(1280usize, 800usize), (1900, 1200)] {
        measure_presentation_case("cockpit-map-rotor", width, height, 30, |_| {});
        measure_presentation_case("sensor-tads-off", width, height, 130, |session| {
            session.rotor_instrument_ticks = 0;
        });
        measure_presentation_case("tads-on", width, height, 130, configure_valid_tads_target);
        measure_presentation_case("closeup-moving-map", width, height, 30, |session| {
            session
                .camera_system
                .select_mode(crate::camera::MODE_RIGHT_MFD);
            session.advance(&empty_input());
        });
        measure_presentation_case("hud-suppressed-fullscreen", width, height, 130, |session| {
            session
                .camera_system
                .select_mode(crate::camera::MODE_FULL_SCREEN);
            session.hud_detail = 0;
            session.advance(&empty_input());
        });
        measure_presentation_case("dynamic-binding", width, height, 130, |session| {
            session.rotor_instrument_ticks = 0;
            configure_dynamic_dead_binding(session);
        });
    }
}

#[test]
#[ignore = "expensive opt-in renderer benchmark"]
fn bench_render_c1m4_1280x800() {
    let archive = [
        "../../../game/install/Cgold.pff",
        "../../game/install/Cgold.pff",
    ]
    .iter()
    .map(Path::new)
    .find(|candidate| candidate.exists())
    .map(|candidate| candidate.to_path_buf());
    let Some(archive) = archive else {
        eprintln!("skipping: CGOLD.PFF not present");
        return;
    };
    let mut vfs = build_vfs(archive.to_str().unwrap());
    let (mut session, _palette) = build_mission_session(&mut vfs, "C1M4", 4);
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    for _ in 0..30 {
        session.advance(&input);
    }
    let mut indexed = vec![0u8; 1280 * 800];
    session.render(&mut indexed);
    let reps = 5;
    cg_render::voxel::reset_negative_mip_cache_stats();
    let start = std::time::Instant::now();
    for _ in 0..reps {
        session.render(&mut indexed);
    }
    let seconds_per_render = start.elapsed().as_secs_f64() / reps as f64;
    let timing = session.last_render_timing;
    let checksum = indexed.iter().fold(0x811c9dc5u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    let (cache_hits, cache_misses) = cg_render::voxel::negative_mip_cache_stats();
    eprintln!(
            "bench c1m4 1280x800: {:.2}ms {:.1}fps checksum={checksum:08x} cache_hits={cache_hits} cache_misses={cache_misses} total={:.2}ms terrain={:.2} setup_sky={:.2} march={:.2} cloud={:.2} objects={:.2} ordnance={:.2} whiteout={:.2} cockpit_hud={:.2} sensor_copy={:.2} cockpit_art={:.2} mfd_pages={:.2} output_copy={:.2}",
            seconds_per_render * 1000.0,
            1.0 / seconds_per_render,
            timing.total.as_secs_f64() * 1000.0,
            timing.terrain.as_secs_f64() * 1000.0,
            timing.terrain_setup_sky.as_secs_f64() * 1000.0,
            timing.terrain_march.as_secs_f64() * 1000.0,
            timing.cloud_plane.as_secs_f64() * 1000.0,
            timing.objects.as_secs_f64() * 1000.0,
            timing.ordnance_effects.as_secs_f64() * 1000.0,
            timing.whiteout.as_secs_f64() * 1000.0,
            timing.cockpit_hud.as_secs_f64() * 1000.0,
            timing.sensor_copy.as_secs_f64() * 1000.0,
            timing.cockpit_art.as_secs_f64() * 1000.0,
            timing.mfd_pages.as_secs_f64() * 1000.0,
            timing.output_copy.as_secs_f64() * 1000.0,
        );
}

#[test]
#[ignore = "expensive opt-in renderer benchmark"]
fn bench_render_c1m4_1900x1200() {
    let archive = [
        "../../../game/install/Cgold.pff",
        "../../game/install/Cgold.pff",
    ]
    .iter()
    .map(Path::new)
    .find(|candidate| candidate.exists())
    .map(|candidate| candidate.to_path_buf());
    let Some(archive) = archive else {
        eprintln!("skipping: CGOLD.PFF not present");
        return;
    };
    let mut vfs = build_vfs(archive.to_str().unwrap());
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M4", 1900, 1200);
    let input = InputState {
        pressed: Vec::new(),
        events: Vec::new(),
        quit: false,
        gamepad: Default::default(),
        mouse_buttons: 0,
        mouse_button_events: 0,
    };
    for _ in 0..30 {
        session.advance(&input);
    }
    let mut indexed = vec![0u8; 1900 * 1200];
    session.render(&mut indexed);
    let reps = 5;
    cg_render::voxel::reset_negative_mip_cache_stats();
    let start = std::time::Instant::now();
    for _ in 0..reps {
        session.render(&mut indexed);
    }
    let seconds_per_render = start.elapsed().as_secs_f64() / reps as f64;
    let timing = session.last_render_timing;
    let checksum = indexed.iter().fold(0x811c9dc5u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    let (cache_hits, cache_misses) = cg_render::voxel::negative_mip_cache_stats();
    eprintln!(
            "bench c1m4 1900x1200: {:.2}ms {:.1}fps checksum={checksum:08x} cache_hits={cache_hits} cache_misses={cache_misses} total={:.2}ms terrain={:.2} setup_sky={:.2} march={:.2} cloud={:.2} objects={:.2} ordnance={:.2} whiteout={:.2} cockpit_hud={:.2} sensor_copy={:.2} cockpit_art={:.2} mfd_pages={:.2} output_copy={:.2}",
            seconds_per_render * 1000.0,
            1.0 / seconds_per_render,
            timing.total.as_secs_f64() * 1000.0,
            timing.terrain.as_secs_f64() * 1000.0,
            timing.terrain_setup_sky.as_secs_f64() * 1000.0,
            timing.terrain_march.as_secs_f64() * 1000.0,
            timing.cloud_plane.as_secs_f64() * 1000.0,
            timing.objects.as_secs_f64() * 1000.0,
            timing.ordnance_effects.as_secs_f64() * 1000.0,
            timing.whiteout.as_secs_f64() * 1000.0,
            timing.cockpit_hud.as_secs_f64() * 1000.0,
            timing.sensor_copy.as_secs_f64() * 1000.0,
            timing.cockpit_art.as_secs_f64() * 1000.0,
            timing.mfd_pages.as_secs_f64() * 1000.0,
            timing.output_copy.as_secs_f64() * 1000.0,
        );
}
