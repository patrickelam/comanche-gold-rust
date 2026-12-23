use super::*;

#[test]
fn radar_objective_seeds_use_oracle_action_clears_and_reconcile_dest_census() {
    let lines: Vec<String> = [
        "if",
        "destroyed, Z",
        "and",
        "destroyed, Y",
        "and",
        "killed, O, 1",
        "then",
        "win",
        "if",
        "destroyed, X",
        "then",
        "text, 1",
    ]
    .iter()
    .map(|line| line.to_string())
    .collect();
    let rules = cg_mission::compile_section(&lines).unwrap();
    let mut sim = cg_core::Sim::new();
    for unit in [25, 25, 24, 24, 24] {
        let mut object = test_player_object(1);
        object.behavior = cg_core::object::Behavior::Structure;
        object.unit = Some(cg_mission::UnitRef(unit));
        sim.objects.spawn(object);
    }

    let seeds = compile_radar_objective_seeds(&rules, &sim);
    assert_eq!(
        seeds[25], 2,
        "the pre-WIN DEST lane reconciles -1 to the initial unit census"
    );
    assert_eq!(
        seeds[24], 3,
        "adjacent pre-WIN DEST lanes accumulate in the same objective cluster"
    );
    assert_eq!(seeds[14], 1, "pre-WIN KILL keeps its byte count operand");
    assert_eq!(
        seeds[23], 0,
        "post-WIN DEST conditions never write the table"
    );
    sim.install_objective_lanes(seeds);
    assert_eq!(radar_objective_count(&sim, cg_mission::UnitRef(25)), 2);
    assert!(hud::radar_object_eligible(
        0x02,
        Some(0),
        radar_objective_count(&sim, cg_mission::UnitRef(25))
    ));
    assert!(hud::radar_object_eligible(
        0x02,
        Some(0),
        radar_objective_count(&sim, cg_mission::UnitRef(24))
    ));

    let mixed_condition_lines: Vec<String> =
        ["if", "destroyed, Z", "and", "time, 1", "then", "win"]
            .iter()
            .map(|line| line.to_string())
            .collect();
    let mixed_condition_rules = cg_mission::compile_section(&mixed_condition_lines).unwrap();
    let mixed_condition_seeds = compile_radar_objective_seeds(&mixed_condition_rules, &sim);
    assert_eq!(
        mixed_condition_seeds[25], 2,
        "a non-DEST/KILL condition does not clear earlier pre-WIN seeds"
    );

    let action_clearing_lines: Vec<String> = [
        "if",
        "destroyed, X",
        "then",
        "text, 1",
        "if",
        "destroyed, Z",
        "and",
        "time, 1",
        "then",
        "win",
    ]
    .iter()
    .map(|line| line.to_string())
    .collect();
    let action_clearing_rules = cg_mission::compile_section(&action_clearing_lines).unwrap();
    let action_clearing_seeds = compile_radar_objective_seeds(&action_clearing_rules, &sim);
    assert_eq!(
        action_clearing_seeds[23], 0,
        "a pre-WIN non-WIN action clears seeds from earlier rules"
    );
    assert_eq!(
        action_clearing_seeds[25], 2,
        "the later pre-WIN objective cluster still seeds its lane"
    );
    assert!(
        !hud::radar_object_eligible(0x02, Some(0), 0),
        "untracked scenery with only collidable bit 0x02 is radar-ineligible"
    );
}

#[test]
fn targets_remaining_count_decrements_only_objective_lane_deaths() {
    let mut sim = cg_core::Sim::new();
    let mut seeds = [0i32; 64];
    seeds[25] = 2;
    sim.install_objective_lanes(seeds);
    assert_eq!(targets_remaining_count(&sim), 2);

    let mut first_object = test_player_object(0);
    first_object.behavior = cg_core::object::Behavior::Vehicle;
    first_object.unit = Some(cg_mission::UnitRef(25));
    sim.objects.spawn(first_object);
    for _ in 0..3 {
        sim.step(&cg_core::SimInputs::default());
    }
    assert_eq!(
        sim.kill_count(cg_mission::UnitRef(25)),
        1,
        "death bookkeeping charged the objective unit"
    );
    assert_eq!(targets_remaining_count(&sim), 1);

    // A second death in the same lane exhausts seed two; a simultaneous
    // non-objective-unit death must not affect DAT_00460b28. The oracle
    // tests the lane before decrementing, so overkill does not drive it
    // negative.
    for unit in [25, 23] {
        let mut object = test_player_object(0);
        object.behavior = cg_core::object::Behavior::Vehicle;
        object.unit = Some(cg_mission::UnitRef(unit));
        sim.objects.spawn(object);
    }
    for _ in 0..3 {
        sim.step(&cg_core::SimInputs::default());
    }
    assert_eq!(sim.kill_count(cg_mission::UnitRef(25)), 2);
    assert_eq!(sim.kill_count(cg_mission::UnitRef(23)), 1);
    assert_eq!(targets_remaining_count(&sim), 0);
}

#[test]
fn real_training_mission_targets_remaining_initial_counts() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    if !archive.exists() {
        eprintln!("skipping: {} not present", archive.display());
        return;
    }
    let mut vfs = build_vfs(archive.to_str().unwrap());
    let expected = [("C1M1", 0), ("C1M4", 21)];
    for (mission_stem, expected_count) in expected {
        let (session, _) = build_mission_session_sized(&mut vfs, mission_stem, 32, 20);
        let count = targets_remaining_count(&session.sim);
        assert_eq!(
            count, expected_count,
            "{mission_stem} initial TARGETS count must match the objective lanes behind its first WIN rule"
        );
    }
}
