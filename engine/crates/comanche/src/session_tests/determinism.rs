use super::*;

fn rust_snapshot_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn check_rust_snapshot(key: &str, actual: &str) -> Result<(), String> {
    let _guard = rust_snapshot_lock()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../analysis/gate/rust-change-snapshots.txt");
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    let found = text.lines().find_map(|line| {
        let (line_key, line_value) = line.split_once('=')?;
        (line_key.trim() == key).then(|| line_value.trim().to_string())
    });
    if found.as_deref() == Some(actual) {
        return Ok(());
    }
    Err(format!(
        "{key}: actual `{actual}` vs snapshot `{}`",
        found.as_deref().unwrap_or("<missing>"),
    ))
}

/// Exact scene construction used by the C1M4 renderer benchmarks: thirty
/// empty simulation advances, one warm-up render, then five repeated
/// renders. The repetition is part of the scenario because the oracle star
/// twinkle LFSR is render state; a single render is a different scene.
fn c1m4_benchmark_digest(width: usize, height: usize) -> Option<cg_harness::FrameDigest> {
    let mut vfs = regression_asset_vfs()?;
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M4", width, height);
    let input = empty_input();
    for _ in 0..30 {
        session.advance(&input);
    }
    let mut indexed = vec![0u8; width * height];
    for _ in 0..6 {
        session.render(&mut indexed);
    }
    Some(session_frame_digest(&session, &indexed))
}

fn mission_scenario_digest(
    mission_stem: &str,
    width: usize,
    height: usize,
    ticks: usize,
    combat: bool,
) -> Option<(u64, cg_harness::FrameDigest, usize)> {
    mission_scenario_digest_with_renderer(
        mission_stem,
        width,
        height,
        ticks,
        combat,
        RendererMode::CpuOriginal,
    )
        .map(|(sim, frame, ordnance, _)| (sim, frame, ordnance))
}

/// Capture a checkpoint sequence inside one continuous mission run. The
/// renders are part of the scenario definition, so render-side persistent
/// state (notably the oracle star twinkle LFSR) advances identically on
/// every repeat run.
fn c1m1_checkpoint_sequence(
    width: usize,
    height: usize,
) -> Option<Vec<(usize, u64, cg_harness::FrameDigest)>> {
    let mut vfs = regression_asset_vfs()?;
    let (mut session, _palette) = build_mission_session_sized(&mut vfs, "C1M1", width, height);
    let input = empty_input();
    let checkpoints = [1usize, 10, 30];
    let mut indexed = vec![0u8; width * height];
    let mut checkpoint_results = Vec::new();
    for tick in 1..=30usize {
        session.advance(&input);
        if checkpoints.contains(&tick) {
            session.render(&mut indexed);
            checkpoint_results.push((
                tick,
                session.sim.digest(),
                session_frame_digest(&session, &indexed),
            ));
        }
    }
    Some(checkpoint_results)
}

#[test]
fn c1m4_night_resolution_matrix_frame_checksums_are_pinned() {
    // Rust change-detector snapshot over the six-render C1M4 night matrix.
    // Oracle truth lives in the maintainer oracle ratchet manifest (not part of this repository).
    const RESOLUTIONS: [(usize, usize); 4] = [(640, 480), (1024, 768), (1280, 800), (1900, 1200)];
    let mut failures = Vec::new();
    for (width, height) in RESOLUTIONS {
        let Some(digest) = c1m4_benchmark_digest(width, height) else {
            return;
        };
        eprintln!(
            "restest c1m4-night {}x{}: pixels={:08x} depth={:08x} nonzero={}",
            width, height, digest.pixels_fnv1a32, digest.depth_fnv1a32, digest.nonzero_pixels,
        );
        assert!(
            digest.nonzero_pixels > width * height / 4,
            "C1M4 night {width}x{height} output is implausibly empty"
        );
        let key = format!("c1m4_night.{width}x{height}");
        let actual = format!(
            "{:08x} {:08x} {}",
            digest.pixels_fnv1a32, digest.depth_fnv1a32, digest.nonzero_pixels,
        );
        if let Err(error) = check_rust_snapshot(&key, &actual) {
            failures.push(error);
        }
    }
    assert!(
        failures.is_empty(),
        "C1M4 night indexed/depth framebuffer snapshots drifted: {}",
        failures.join("; "),
    );
}

#[test]
fn c1m1_day_multiframe_checkpoint_sequence_is_deterministic() {
    let Some(first) = c1m1_checkpoint_sequence(640, 480) else {
        return;
    };
    let Some(second) = c1m1_checkpoint_sequence(640, 480) else {
        panic!("assets present for first C1M1 run but not its deterministic repeat");
    };
    assert_eq!(
        first, second,
        "the same continuous C1M1 input/render sequence must be byte-identical when rebuilt"
    );
    assert_eq!(first.len(), 3);
    let mut failures = Vec::new();
    for (tick, sim_digest, frame) in &first {
        eprintln!(
                "restest c1m1-day checkpoint tick={tick}: sim={sim_digest:016x} pixels={:08x} depth={:08x} nonzero={}",
                frame.pixels_fnv1a32, frame.depth_fnv1a32, frame.nonzero_pixels,
            );
        assert!(
            frame.nonzero_pixels > frame.width * frame.height / 4,
            "C1M1 day checkpoint {tick} output is implausibly empty"
        );
        let key = format!("c1m1_day.tick{tick}");
        let actual = format!(
            "{sim_digest:016x} {:08x} {:08x} {}",
            frame.pixels_fnv1a32, frame.depth_fnv1a32, frame.nonzero_pixels,
        );
        if let Err(error) = check_rust_snapshot(&key, &actual) {
            failures.push(error);
        }
    }
    assert_ne!(
        first[0].1, first[1].1,
        "checkpoint sim digests must advance"
    );
    assert_ne!(
        first[1].1, first[2].1,
        "checkpoint sim digests must advance"
    );
    assert!(
        failures.is_empty(),
        "C1M1 day checkpoint snapshots drifted: {}",
        failures.join("; "),
    );
}

#[test]
fn day_night_and_combat_mission_scenarios_are_deterministic() {
    let scenarios = [
        ("c1m1-day", "C1M1", 30usize, false),
        ("c1m2-combat", "C1M2", 180usize, true),
        ("c1m4-night", "C1M4", 30usize, false),
    ];
    let mut failures = Vec::new();
    for (name, mission_stem, ticks, combat) in scenarios {
        let Some(first) = mission_scenario_digest(mission_stem, 640, 480, ticks, combat) else {
            return;
        };
        let Some(second) = mission_scenario_digest(mission_stem, 640, 480, ticks, combat) else {
            panic!("assets present for first {name} run but not its deterministic repeat");
        };
        assert_eq!(
            first, second,
            "{name} must produce byte-identical sim and frame digests when rebuilt and replayed"
        );
        let (sim_digest, frame, max_ordnance) = first;
        eprintln!(
                "restest {name} 640x480 ticks={ticks}: sim={sim_digest:016x} pixels={:08x} depth={:08x} nonzero={} max_ordnance={max_ordnance}",
                frame.pixels_fnv1a32, frame.depth_fnv1a32, frame.nonzero_pixels,
            );
        assert!(
            frame.nonzero_pixels > frame.width * frame.height / 4,
            "{name} output is implausibly empty"
        );
        if combat {
            assert!(
                max_ordnance > 0,
                "{name} must exercise live ordnance through the normal input/fire path"
            );
        }
        let key = format!("scenario.{name}");
        let actual = format!(
            "{sim_digest:016x} {:08x} {:08x} {} {max_ordnance}",
            frame.pixels_fnv1a32, frame.depth_fnv1a32, frame.nonzero_pixels,
        );
        if let Err(error) = check_rust_snapshot(&key, &actual) {
            failures.push(error);
        }
    }
    assert!(
        failures.is_empty(),
        "mission scenario snapshots drifted: {}",
        failures.join("; "),
    );
}
