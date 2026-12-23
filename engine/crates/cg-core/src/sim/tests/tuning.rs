use super::*;

// ---- gameplay tuning profiles -------------------------------------------

fn tuning_group(health: u16, range: u16, ammo: u16, weapons: u8) -> GroupTuning {
    GroupTuning {
        health_percent: health,
        range_percent: range,
        ammo_percent: ammo,
        disabled_weapons: weapons,
    }
}

#[test]
fn tuning_side_classification_covers_players_allies_enemies_neutral() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    // 0x40 bad-team hostile NPC, 0x80 good-team friendly NPC, an untagged
    // structure, and a projectile - the last two must stay stock.
    let enemy_id = sim.objects.spawn(npc_helicopter(7, 0x42));
    let ally_id = sim.objects.spawn(npc_helicopter(8, 0x82));
    let neutral_id = sim.objects.spawn(ground_vehicle(9, 0x02));
    let projectile_id = sim.objects.spawn(rocket(0, 0));

    assert_eq!(sim.tuning_side_for_object(player_id), Some(TuningSide::Player));
    assert_eq!(sim.tuning_side_for_object(enemy_id), Some(TuningSide::Enemies));
    assert_eq!(sim.tuning_side_for_object(ally_id), Some(TuningSide::Allies));
    assert_eq!(sim.tuning_side_for_object(neutral_id), None, "untagged objects are stock");
    assert_eq!(sim.tuning_side_for_object(projectile_id), None, "ordnance never tunes");
    // The observer-side index API resolves player slots identically even
    // though the player object also carries the good-team flag.
    assert_eq!(
        sim.tuning_side_for_index(player_id.index, 0xb3),
        Some(TuningSide::Player)
    );
    assert_eq!(
        sim.tuning_side_for_index(enemy_id.index, 0x42),
        Some(TuningSide::Enemies)
    );
    assert_eq!(sim.tuning_side_for_index(neutral_id.index, 0x02), None);
}

#[test]
fn tuning_health_scales_registration_and_initial_hull_once() {
    let mut sim = Sim::new();
    sim.tuning.enemies = tuning_group(200, 100, 100, 0);
    sim.tuning.player = tuning_group(50, 100, 100, 0);

    // Enemy ground vehicle: registration hit_points doubles; a hull that
    // still equals the stock count receives the scaled value.
    let enemy_id = sim.objects.spawn(ground_vehicle(3, 0x42));
    sim.objects.get_mut(enemy_id).unwrap().hull = 50;
    let mut enemy_registration = test_registration(MoveFamily::GroundVehicle, None);
    enemy_registration.hit_points = 50;
    sim.register_object_type(enemy_id, enemy_registration);
    let registration_key = object_key(enemy_id.index, enemy_id.generation);
    assert_eq!(sim.destruction.get(&registration_key).unwrap().registration.hit_points, 100);
    assert_eq!(sim.objects.get(enemy_id).unwrap().hull, 100);

    // A neutral object with identical registration stays stock.
    let neutral_id = sim.objects.spawn(ground_vehicle(4, 0x02));
    sim.objects.get_mut(neutral_id).unwrap().hull = 50;
    let mut neutral_registration = test_registration(MoveFamily::GroundVehicle, None);
    neutral_registration.hit_points = 50;
    sim.register_object_type(neutral_id, neutral_registration);
    let registration_key = object_key(neutral_id.index, neutral_id.generation);
    assert_eq!(sim.destruction.get(&registration_key).unwrap().registration.hit_points, 50);
    assert_eq!(sim.objects.get(neutral_id).unwrap().hull, 50);

    // Player-side registration uses the explicit side entry point (player
    // slots are not yet installed when their type registration runs).
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    sim.objects.get_mut(player_id).unwrap().hull = 500;
    let mut player_registration = test_registration(MoveFamily::Aircraft, None);
    player_registration.hit_points = 500;
    player_registration.flags = 0xb3;
    sim.register_object_type_for_side(player_id, player_registration, Some(TuningSide::Player));
    let registration_key = object_key(player_id.index, player_id.generation);
    assert_eq!(sim.destruction.get(&registration_key).unwrap().registration.hit_points, 250);
    assert_eq!(sim.objects.get(player_id).unwrap().hull, 250);
}

#[test]
fn tuning_stock_registration_is_byte_identical() {
    let mut sim = Sim::new();
    assert!(sim.tuning.is_stock());
    let enemy_id = sim.objects.spawn(ground_vehicle(3, 0x42));
    sim.objects.get_mut(enemy_id).unwrap().hull = 50;
    let mut stock_registration = test_registration(MoveFamily::GroundVehicle, None);
    stock_registration.hit_points = 50;
    sim.register_object_type(enemy_id, stock_registration);
    let registration_key = object_key(enemy_id.index, enemy_id.generation);
    assert_eq!(sim.destruction.get(&registration_key).unwrap().registration.hit_points, 50);
    assert_eq!(sim.objects.get(enemy_id).unwrap().hull, 50);
}

#[test]
fn tuning_ammo_scales_npc_aircraft_byte_lanes_at_construction() {
    let mut sim = Sim::new();
    sim.tuning.enemies = tuning_group(100, 100, 50, 0);
    sim.tuning.allies = tuning_group(100, 100, 0, 0);

    // Enemy HELO: default lanes [32,6,10] scale round-half-up to [16,3,5].
    let enemy_id = sim.objects.spawn(npc_helicopter(5, 0x42));
    sim.configure_aircraft(enemy_id, "helo", 0, 0xf1);
    let enemy_state = sim.aircraft_ai_state(enemy_id).unwrap();
    assert_eq!(enemy_state.ammo, [16, 3, 5]);

    // Ally with ammo 0 empties every finite lane.
    let ally_id = sim.objects.spawn(npc_helicopter(6, 0x82));
    sim.configure_aircraft(ally_id, "helo", 0, 0xf1);
    let ally_state = sim.aircraft_ai_state(ally_id).unwrap();
    assert_eq!(ally_state.ammo, [0, 0, 0]);

    // A stock observer group leaves lanes untouched.
    let neutral_id = sim.objects.spawn(npc_helicopter(7, 0x02));
    sim.configure_aircraft(neutral_id, "helo", 0, 0xf1);
    let neutral_state = sim.aircraft_ai_state(neutral_id).unwrap();
    assert_eq!(neutral_state.ammo, [32, 6, 10]);
}

#[test]
fn tuning_weapon_toggle_suppresses_npc_fire_at_acceptance() {
    let mut sim = Sim::new();
    sim.tuning.enemies = tuning_group(100, 100, 100, weapon_toggle::CANNON);
    let enemy_object = npc_helicopter(8, 0x42);
    let enemy_id = sim.objects.spawn(enemy_object);
    sim.configure_aircraft(enemy_id, "helo", 0, 0x31);
    let mut aircraft_state = sim.aircraft_ai_state(enemy_id).unwrap();
    aircraft_state.controls.bytes[4] = 1;
    aircraft_state.controls.bytes[7] = 0; // cannon mode
    let enemy_snapshot = sim.objects.get(enemy_id).unwrap().clone();
    assert!(
        sim.aircraft_weapon_spawn(enemy_id.index, &enemy_snapshot, &mut aircraft_state, &[]).is_none(),
        "disabled cannon category produces no shot"
    );

    // The same unit keeps firing a non-suppressed category: rockets mode.
    aircraft_state.controls.bytes[7] = 1;
    let fired_projectile = sim
        .aircraft_weapon_spawn(enemy_id.index, &enemy_snapshot, &mut aircraft_state, &[]);
    assert!(fired_projectile.is_some(), "unsuppressed rocket lane still fires");

    // A stock-profile enemy fires the cannon normally.
    let mut sim = Sim::new();
    let enemy_id = sim.objects.spawn(npc_helicopter(8, 0x42));
    sim.configure_aircraft(enemy_id, "helo", 0, 0x31);
    let mut aircraft_state = sim.aircraft_ai_state(enemy_id).unwrap();
    aircraft_state.controls.bytes[4] = 1;
    aircraft_state.controls.bytes[7] = 0;
    let enemy_snapshot = sim.objects.get(enemy_id).unwrap().clone();
    assert!(sim.aircraft_weapon_spawn(enemy_id.index, &enemy_snapshot, &mut aircraft_state, &[]).is_some());
}

#[test]
fn tuning_range_scales_observer_scan_gate_not_target_radius() {
    // The observer's group range percent scales the candidate gate; the
    // target's stored detection radius is never rewritten.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.tuning.player = tuning_group(100, 200, 100, 0);
    sim.tuning.enemies = tuning_group(100, 50, 100, 0);

    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x40;
    let target_id = sim.objects.spawn(target_object);
    register_target_visibility(&mut sim, target_id, 0x1000);
    let target_snapshot = sim.objects.get(target_id).unwrap().clone();
    let base_radius = sim.detection_radius(target_id.index, &target_snapshot);
    assert!(base_radius > 0, "registered visibility yields a nonzero gate");

    let player_id = sim.player.unwrap();
    let player_scan_radius =
        sim.observer_scan_radius(player_id.index, 0xb3, target_id.index, &target_snapshot);
    let expected_player_radius = tuning_group(100, 200, 100, 0).scale_scan_radius(base_radius as u32);
    assert_eq!(player_scan_radius, expected_player_radius, "player observer doubles the gate");

    let enemy_id = sim.objects.spawn(npc_helicopter(9, 0x42));
    let enemy_scan_radius =
        sim.observer_scan_radius(enemy_id.index, 0x42, target_id.index, &target_snapshot);
    let expected_enemy_radius = tuning_group(100, 50, 100, 0).scale_scan_radius(base_radius as u32);
    assert_eq!(enemy_scan_radius, expected_enemy_radius, "enemy observer halves the gate");

    // Untagged observers stay stock regardless of profile.
    let neutral_id = sim.objects.spawn(npc_helicopter(10, 0x02));
    let neutral_scan_radius =
        sim.observer_scan_radius(neutral_id.index, 0x02, target_id.index, &target_snapshot);
    assert_eq!(neutral_scan_radius, base_radius as u32, "neutral observer keeps the stock gate");
}

/// Spawn a scan target directly ahead of the test player at `distance`,
/// with a registered visibility radius of `type_a8`. Returns the id and
/// the target's stock detection radius.
fn spawn_visibility_target(sim: &mut Sim, distance: i64, type_a8: i64) -> (ObjectId, i64) {
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x40;
    // Oracle forward at yaw zero is negative world z.
    target_object.z = -distance;
    let target_id = sim.objects.spawn(target_object);
    register_target_visibility(sim, target_id, type_a8);
    let target_snapshot = sim.objects.get(target_id).unwrap().clone();
    let radius = sim.detection_radius(target_id.index, &target_snapshot);
    (target_id, radius)
}

#[test]
fn tuning_range_retains_direct_lock_beyond_stock_radius() {
    // Acquisition at the tuned radius must survive the every-8-tick
    // retention refresh: the lock was dropping immediately because the
    // refresh re-imposed the target's stock visibility radius.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.tuning.player = tuning_group(100, 200, 100, 0);
    // Stock radius R; at 1.5 R the target is outside the stock gate but
    // inside the doubled tuned gate.
    let stock_gate_radius = {
        let mut scratch_sim = Sim::new();
        spawn_player(&mut scratch_sim);
        let (_, radius) = spawn_visibility_target(&mut scratch_sim, 1_000, 0x1000);
        radius
    };
    assert!(stock_gate_radius > 0, "registered visibility yields a nonzero gate");
    let target_distance = stock_gate_radius + stock_gate_radius / 2;
    let (target_id, _) = spawn_visibility_target(&mut sim, target_distance, 0x1000);

    cycle_once(&mut sim);
    assert_eq!(
        sim.current_target,
        Some(target_id),
        "tuned acquisition locks beyond the stock radius"
    );
    for _ in 0..16 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(
        sim.current_target,
        Some(target_id),
        "retention refresh must use the observer's tuned radius"
    );

    // Stock control: the same target cannot even be acquired.
    let mut stock_sim = Sim::new();
    spawn_player(&mut stock_sim);
    spawn_visibility_target(&mut stock_sim, target_distance, 0x1000);
    cycle_once(&mut stock_sim);
    assert_eq!(stock_sim.current_target, None, "stock gate rejects the same target");
}

#[test]
fn tuning_range_memory_refresh_reaches_tuned_radius() {
    // Memory maintenance refreshes positions through the same observer-side
    // radius: a memorized target inside the tuned profile stays valid
    // instead of freezing stale at the stock boundary.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.tuning.player = tuning_group(100, 200, 100, 0);
    let stock_gate_radius = {
        let mut scratch_sim = Sim::new();
        spawn_player(&mut scratch_sim);
        let (_, radius) = spawn_visibility_target(&mut scratch_sim, 1_000, 0x1000);
        radius
    };
    let target_distance = stock_gate_radius + stock_gate_radius / 2;
    let (target_id, _) = spawn_visibility_target(&mut sim, target_distance, 0x1000);

    // Tab pulse: memory mode plus the immediate rebuild scan.
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert_eq!(sim.current_target, Some(target_id), "memory scan memorizes the tuned-range target");
    // Reach the every-16 maintenance instant.
    for _ in 0..20 {
        sim.step(&SimInputs::default());
    }
    let memory_slot = sim.target_memory.slots[0];
    assert_eq!(memory_slot.id, Some(target_id), "memory retention keeps the target id");
    assert!(memory_slot.valid, "memory LOS refresh uses the tuned radius");
}

#[test]
fn tuning_nonstock_enters_sim_digest() {
    // Stock tuning contributes nothing; a non-stock profile is mixed into
    // the digest so peers with different effective profiles desync loudly.
    let mut sim_a = Sim::new();
    let mut sim_b = Sim::new();
    spawn_player(&mut sim_a);
    spawn_player(&mut sim_b);
    assert_eq!(sim_a.digest(), sim_b.digest(), "identical stock sims digest equally");
    sim_b.tuning.enemies = tuning_group(200, 100, 100, 0);
    assert_ne!(sim_a.digest(), sim_b.digest(), "non-stock profile changes the digest");
}
