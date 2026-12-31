use super::*;

fn set_aircraft_disabled_weapons(sim: &mut Sim, disabled_weapons: u8) {
    sim.player_vehicle.disabled_weapons = disabled_weapons;
    if let crate::vehicle::PlayerPlatform::Aircraft(mut vehicle) = sim.player_platform {
        vehicle.disabled_weapons = disabled_weapons;
        sim.player_platform = crate::vehicle::PlayerPlatform::Aircraft(vehicle);
    }
}

#[test]
fn end_rule_terminates_mission_after_deadline() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let trigger_lines: Vec<String> = ["if", "time, 1", "then", "end"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    // Oracle TIME means after the deadline, and the interpreter runs on
    // 32-tick cadence of the post-increment mission tick. Tick 64 is the
    // first cadence point after 60, produced by the step from tick 63.
    sim.tick = 63;
    sim.step(&SimInputs::default());
    assert_eq!(sim.mission_state, 2, "END effect applied");
}

#[test]
fn kill_condition_observes_once_only_death_bookkeeping() {
    let mut sim = Sim::new();
    let typed_id = spawn_typed(&mut sim, Behavior::Vehicle, MoveFamily::GroundVehicle, Some(MoveFamily::Null));
    // Group B is oracle group byte 1; use a second object with that unit
    // because the typed helper uses 99 for direct counts.
    let mut dead_target = rocket(0, 0);
    dead_target.behavior = Behavior::Vehicle;
    dead_target.unit = Some(cg_mission::UnitRef(1));
    dead_target.hull = 0;
    sim.objects.spawn(dead_target);
    sim.objects.get_mut(typed_id).unwrap().hull = 0;
    let trigger_lines: Vec<String> = ["if", "kill, b, 1", "then", "win"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 32;
    sim.step(&SimInputs::default());
    assert_eq!(sim.mission_state, 0, "death happens after that tick's trigger evaluation");
    for _ in 0..32 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.mission_state, 1, "KILL condition fires from death bookkeeping");
}

#[test]
fn near_distance_compares_raw_object_position_units() {
    let mission_wins_at = |waypoint_offset: i64| {
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        sim.player_waypoints = vec![(waypoint_offset, 0)];
        let trigger_lines: Vec<String> = ["if", "nearer, 800, A1", "then", "win"]
            .iter()
            .map(|token| token.to_string())
            .collect();
        sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
        // First interpreter evaluation is the step producing oracle tick 32.
        sim.tick = 31;
        sim.step(&SimInputs::default());
        sim.mission_state == 1
    };
    // Positions are the oracle's own object-position units with no
    // compression: 800 trigger feet are 800 * 87_381 position units
    // exactly as the oracle's raw dword comparison evaluates them
    // (position-units-spec). The oracle's sign-xor magnitude is exact
    // for positive deltas and one low for negative deltas; the player
    // sits at the origin so a positive waypoint offset yields a
    // negative delta and the effective outward boundary is one unit
    // wider than the nominal radius.
    assert!(mission_wins_at(800 * 87_381), "inclusive exact boundary fires");
    assert!(mission_wins_at(800 * 87_381 + 1), "negative-side truncation still fires one unit out");
    assert!(!mission_wins_at(800 * 87_381 + 2), "two units outside does not fire");
}

#[test]
fn player_waypoint_latch_fires_waypoint_rule_without_route_ordering() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    // A1 and A2 are position-table entries 0 and 1. The player starts
    // within capture range of A2 only; ordered progression would require
    // A1 first, while the oracle bitmap latches A2 independently.
    sim.player_waypoints = vec![(0, 0), (1000 * 87_381, 0)];
    sim.objects.get_mut(player_id).unwrap().x = 1000 * 87_381;
    let trigger_lines: Vec<String> = ["if", "waypoint, P, A2", "then", "win"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    // The single-player caseD proximity scan first opens at mission tick 8:
    // (mission_tick & 0x37) == 0, not on the first simulation step.
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.highest_waypoint, 1);
    assert!(sim.waypoint_latch(UnitRef(15), UnitRef(1)));
    assert!(!sim.waypoint_latch(UnitRef(15), UnitRef(0)), "A1 is not implied by A2");
    for _ in 0..32 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.mission_state, 1, "WIN effect applied on the following trigger evaluation");
}

#[test]
fn hellfire_ammo_rule_fires_for_capable_airframe_with_zero_count() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.weapons.hellfires = 0;
    assert_eq!(sim.player_vehicle.disabled_weapons, 0);
    let trigger_lines: Vec<String> = ["if", "hellfire, 0", "then", "win"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 31;
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.mission_state, 1,
        "a hellfire-capable airframe keeps the oracle's zero-count semantics"
    );
}

#[test]
fn hellfire_ammo_rule_is_suppressed_for_airframes_that_cannot_carry() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.weapons.hellfires = 0;
    set_aircraft_disabled_weapons(&mut sim, crate::sim::weapon_toggle::HELLFIRES);
    let trigger_lines: Vec<String> = ["if", "hellfire, 0", "then", "win"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 31;
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.mission_state, 0,
        "an airframe authored unable to carry hellfires can never be 'out' of them"
    );
    // A parallel class the airframe does carry still evaluates normally:
    // capability gating is per weapon class, not per airframe.
    sim.mission_state = 0;
    sim.weapons.rockets = 0;
    set_aircraft_disabled_weapons(&mut sim, crate::sim::weapon_toggle::ROCKETS);
    let trigger_lines: Vec<String> = ["if", "rocket, 0", "then", "win"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 63;
    sim.step(&SimInputs::default());
    assert_eq!(sim.mission_state, 0, "the rocket class is suppressed independently");
    set_aircraft_disabled_weapons(&mut sim, crate::sim::weapon_toggle::HELLFIRES);
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 95;
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.mission_state, 1,
        "rockets remain live when only hellfires are disabled"
    );
}

#[test]
fn ammo_rules_are_suppressed_for_ground_slots_absent_from_armament_table() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(
        super::ground::test_drive_profile(crate::vehicle::GroundChassisKind::Tracked),
    );
    sim.weapons.rockets = 0;
    sim.weapons.stingers = 0;
    sim.weapons.hellfires = 0;
    let trigger_lines: Vec<String> = [
        "if", "rocket, 0", "then", "win",
        "if", "stinger, 0", "then", "win",
        "if", "hellfire, 0", "then", "win",
    ]
    .iter()
    .map(|token| token.to_string())
    .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 31;
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.mission_state, 0,
        "a cannon-only ground vehicle is never 'out' of weapon classes it cannot carry"
    );
}

#[test]
fn ground_zero_capacity_table_entry_still_counts_as_weapon_capability() {
    const ZERO_CAPACITY_ROCKETS: &[crate::vehicle::GroundWeaponProfile] = &[
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Rockets,
            discharge: crate::vehicle::GroundDischargeKind::Gun3,
            damage: crate::vehicle::GroundWeaponDamage::ROCKET,
            gun_class: None,
            cadence_ticks: 16,
            capacity: 0,
            mounts: &[],
            muzzle_velocity: 873_810,
        },
    ];

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut profile = super::ground::test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = ZERO_CAPACITY_ROCKETS;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    sim.weapons.rockets = 0;
    let trigger_lines: Vec<String> = ["if", "rocket, 0", "then", "win"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    sim.tick = 31;
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.mission_state, 1,
        "a zero roster count still evaluates when the table entry makes the lane loadable"
    );
}

#[test]
fn active_waypoint_cursor_advances_only_on_active_capture_and_wraps() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    sim.player_waypoints = vec![(0, 0), (1000 * 87_381, 0), (2000 * 87_381, 0)];
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.active_waypoint, 1, "capturing A1 advances the cursor to A2");
    sim.objects.get_mut(player_id).unwrap().x = 1000 * 87_381;
    // The next open proximity scan is tick 64, not every eighth tick.
    for _ in 0..56 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.active_waypoint, 2, "capturing active A2 advances to A3");
    sim.objects.get_mut(player_id).unwrap().x = 2000 * 87_381;
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.active_waypoint, 0, "final occupied ordinal links back to zero");
}

