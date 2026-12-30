use super::*;

#[test]
fn semantic_end_mission_command_latches_oracle_end_sequence() {
    let mut sim = Sim::new();
    assert!(!sim.mission_ended());
    sim.step(&SimInputs { end_mission_command: true, ..SimInputs::default() });
    assert!(sim.mission_ended());
}

#[test]
fn player_water_contact_sinks_instead_of_landing_on_surface() {
    let mut sim = Sim::new();
    let mut services = flat_flight_services();
    services.terrain_character = Some(Box::new(|_, _| 0xf0));
    sim.flight = Some(services);
    spawn_player(&mut sim);
    let player = sim.player.unwrap();

    sim.step(&SimInputs::default());

    let player_object = sim.objects.get(player).unwrap();
    assert!(
        player_object.alt < 0,
        "the water contact arm must not clamp the player to the land plane: alt={:#x}",
        player_object.alt
    );
    assert!(
        !player_object.dynamics.ground_contact_prev,
        "nonfatal partial submersion is not ground contact"
    );
}

#[test]
fn player_water_full_submersion_enters_wreck_chain() {
    let mut sim = Sim::new();
    let mut services = flat_flight_services();
    services.terrain_character = Some(Box::new(|_, _| 0xf0));
    sim.flight = Some(services);
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    sim.objects.get_mut(player).unwrap().alt = -cg_mission::position_units_for_feet(12);

    sim.step(&SimInputs::default());
    assert_eq!(sim.objects.get(player).unwrap().hull, 0);

    sim.step(&SimInputs::default());
    let player_object = sim.objects.get(player).unwrap();
    assert_eq!(
        player_object.behavior,
        Behavior::FixedWing,
        "the fatal contact latch retemplates the caseD hulk onto the FALL wreck lane"
    );
    let key = object_key(player.index, player_object.generation);
    assert_eq!(
        sim.destruction.get(&key).map(|state| state.phase),
        Some(DeathPhase::FallingWreck)
    );
}

#[test]
fn mission_end_draw_overrides_live_player_axes_and_collective() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 500 * 87_381;
        player_object.dynamics.rotor_rail = 0x4000_0000;
        player_object.dynamics.rotor_out = 0x4000_0000;
        player_object.dynamics.target = player_object.alt as i32;
        player_object.dynamics.agl = player_object.alt as i32;
        player_object.dynamics.agl_prev = player_object.alt as i32;
        player_object.dynamics.agl_prev2 = player_object.alt as i32;
    }
    sim.mission_ended = true;
    let start_alt = sim.objects.get(player).unwrap().alt;
    let inputs = SimInputs {
        flight: FlightInput {
            pitch: 1020,
            roll: 1020,
            yaw: 1020,
            collective: 0,
            right_shift: false,
        },
        ..SimInputs::default()
    };

    for _ in 0..90 {
        sim.step(&inputs);
    }

    let player_object = sim.objects.get(player).unwrap();
    assert!(
        player_object.alt > start_alt,
        "oracle end-of-mission packed-control rewrite must override even zero collective and climb: start={start_alt} end={}",
        player_object.alt
    );
}

#[test]
fn wingman_order5_is_object_bound_and_drives_scout_flight() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 100 * 87_381;
        player_object.yaw = 0x2000_0000;
    }
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.x = 300 * 87_381;
    wing_object.z = 300 * 87_381;
    wing_object.alt = 100 * 87_381;
    // Exercise formation motion with an already-spooled rotor. The oracle
    // startup gate is separate: targetless navigation never writes bit 0x02.
    wing_object.dynamics.rotor_rail = 0x4000_0000;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);
    let start = sim.objects.get(wing).unwrap().clone();

    sim.post_wingman_order(5);
    for _ in 0..96 {
        sim.step(&SimInputs::default());
    }

    assert_eq!(sim.last_wingman_command, 5);
    assert_eq!(
        sim.wingman_behavior_command, None,
        "accepting object consumes its one-shot order copy"
    );
    assert_ne!(
        sim.wingman_command_goal,
        (0, 0),
        "order 5 writes the scout-ahead destination"
    );
    let state = sim.aircraft_ai_state(wing).unwrap();
    assert_eq!(
        state.controls.bytes[6] & 0x02,
        0,
        "formation navigation does not bypass the oracle rotor-start gate"
    );
    assert!(matches!(
        state.controls.bytes[3],
        0xc3 | 0xe6 | 0x87 | 0xff | 0xcd
    ));
    let wing_now = sim.objects.get(wing).unwrap();
    assert!(
        wing_now.x != start.x || wing_now.z != start.z || wing_now.vx != 0 || wing_now.vz != 0,
        "accepted formation order produces fixed-wing motion"
    );
}

#[test]
fn wing_startup_gate_uses_raw_leader_control_byte() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        player.x = -500 * 87_381;
        player.z = 500 * 87_381;
    }
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    set_ground_phase(&mut sim, wing.index, 0);
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.aircraft_ai_state(wing).unwrap().controls.bytes[6] & 0x02,
        0,
        "zero packed leader collective does not start the WING rotor"
    );
    assert_eq!(sim.objects.get(wing).unwrap().dynamics.rotor_rail, 0);

    set_ground_phase(&mut sim, wing.index, 0);
    sim.step(&SimInputs {
        flight: FlightInput { collective: 4, ..FlightInput::default() },
        ..SimInputs::default()
    });
    assert_ne!(
        sim.aircraft_ai_state(wing).unwrap().controls.bytes[6] & 0x02,
        0,
        "the nonzero packed control-record byte starts the rotor"
    );
}

#[test]
fn wing_startup_gate_has_oracle_timeout() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        player.x = -500 * 87_381;
        player.z = 500 * 87_381;
    }
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    for _ in 0..0x4c0 {
        sim.step(&SimInputs::default());
    }
    assert_ne!(
        sim.aircraft_ai_state(wing).unwrap().controls.bytes[6] & 0x02,
        0,
        "the 0x4b0 mission-tick startup timeout starts the rotor"
    );
}

#[test]
fn wing_valid_target_rotor_start_does_not_open_aux_rail() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        player.x = -500 * 87_381;
        player.z = 500 * 87_381;
    }
    let mut target_object = ground_vehicle(15, 0x43);
    target_object.x = 400 * 87_381;
    target_object.z = -400 * 87_381;
    target_object.alt = 100 * 87_381;
    target_object.hull = 10_000;
    let target = sim.objects.spawn(target_object);
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);
    let key = object_key(wing.index, wing.generation);
    sim.helicopter_ai.get_mut(&key).unwrap().target = Some(target);

    set_ground_phase(&mut sim, wing.index, 16);
    sim.step(&SimInputs::default());

    let controls = sim.aircraft_ai_state(wing).unwrap().controls;
    assert_ne!(controls.bytes[6] & 0x02, 0, "valid-target engagement starts the rotor");
    assert_eq!(
        controls.bytes[6] & 0x04,
        0,
        "0045c146 writes only rotor bit 0x02; aux actuator bit 0x04 belongs to the ordnance gate"
    );
}

#[test]
fn wing_obstruction_scan_writes_lift_and_suppresses_navigation() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        player.x = -500 * 87_381;
        player.z = 500 * 87_381;
    }
    let mut tower_object = rocket(0, 0);
    tower_object.behavior = Behavior::Structure;
    tower_object.unit = Some(cg_mission::UnitRef(21));
    tower_object.flags = 0x43;
    tower_object.x = 20 * 87_381;
    tower_object.z = 0;
    tower_object.alt = 0;
    tower_object.hull = 10_000;
    sim.objects.spawn(tower_object);
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    // Prime the shared x-sort neighbor table: `0044fba8` rebuilds it only on
    // ticks ≡0 mod 16 and `set_ground_phase` jumps straight to the subject's
    // mid-window AI phase, so without a tick-0 step the scan sees an empty
    // table that the oracle never has once play has begun.
    sim.step(&SimInputs::default());
    set_ground_phase(&mut sim, wing.index, 0);
    sim.step(&SimInputs::default());

    let state = sim.aircraft_ai_state(wing).unwrap();
    assert_eq!(
        state.controls.bytes[3], 0xff,
        "an obstruction below the wing uses the oracle full-lift response"
    );
    assert_eq!(
        state.controls.bytes[1], 0,
        "the hit jumps directly to the physics tail instead of writing navigation bytes"
    );
}

#[test]
fn wing_obstruction_scan_wraps_the_x_sorted_ring() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        player.x = 1000 * 87_381;
        player.z = 1000 * 87_381;
    }
    let mut tower_object = rocket(0, 0);
    tower_object.behavior = Behavior::Structure;
    tower_object.unit = Some(cg_mission::UnitRef(21));
    tower_object.flags = 0x43;
    tower_object.x = 2 * 87_381;
    tower_object.z = 0;
    tower_object.alt = 100 * 87_381;
    tower_object.hull = 10_000;
    sim.objects.spawn(tower_object);
    let mut wing_object = fixed_wing(8, 0xb3);
    // The subject is just below the unsigned dword wrap and the victim just
    // above zero. They are four feet apart on the torus but sit at opposite
    // ends of the x-sorted table, so only the oracle's five-entry circular
    // guard copy can connect the scan. The extra altitude margin keeps the
    // wing at/above the victim after the priming tick's gravity integration.
    wing_object.x = -2 * 87_381;
    wing_object.z = 0;
    wing_object.alt = 100 * 87_381 + 4 * 1552;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    // Prime the shared x-sort neighbor table on a rebuild tick; the phase
    // jump below lands mid-window where the scan reads the stale table.
    sim.step(&SimInputs::default());
    set_ground_phase(&mut sim, wing.index, 0);
    sim.step(&SimInputs::default());

    assert_eq!(
        sim.aircraft_ai_state(wing).unwrap().controls.bytes[3],
        0xff,
        "the circular x-sort guard scan finds the wrap-adjacent victim at/below the wing"
    );
}

#[test]
fn wing_obstruction_backward_wrap_skips_the_forward_tail_guard_entries() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        // Sorted index 1: far enough in raw x to terminate the forward scan.
        player.x = 0x1000_0000;
        player.z = 0;
    }
    for spawn_x in [0x1001_0000i64, 0x1002_0000, 0x1003_0000] {
        let mut filler = rocket(0, 0);
        filler.behavior = Behavior::Structure;
        filler.flags = 0x43;
        filler.x = spawn_x;
        filler.hull = 10_000;
        sim.objects.spawn(filler);
    }
    let mut victim = rocket(0, 0);
    victim.behavior = Behavior::Structure;
    victim.flags = 0x43;
    victim.x = -2 * 87_381;
    victim.z = 0;
    victim.alt = 0;
    victim.hull = 10_000;
    sim.objects.spawn(victim);

    let mut wing_object = fixed_wing(8, 0xb3);
    // Sorted index 0. The victim is close across the unsigned x wrap, but it
    // is the highest-x tail entry. Oracle low-guard bytes copy sorted entries
    // count-6..count-2, so the backward pass never revisits that top entry.
    wing_object.x = 2 * 87_381;
    wing_object.z = 0;
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    set_ground_phase(&mut sim, wing.index, 0);
    sim.step(&SimInputs::default());

    assert_ne!(
        sim.aircraft_ai_state(wing).unwrap().controls.bytes[3],
        0xff,
        "the byte-copied low guard skips the highest-x victim instead of modulo-wrapping to it"
    );
}

/// C1M4 object21's tick-4 obstruction geometry: the HIND is just behind a
/// HANGAR2D in forward x order and above the hangar origin. The oracle scan
/// hit therefore writes 0xff and jumps over the terrain-escape RNG writer.
#[test]
fn helo_obstruction_hit_above_hangar_bypasses_terrain_escape() {
    fn register_radius(sim: &mut Sim, object_id: ObjectId, family: MoveFamily, radius: i64) {
        let mut registration = test_registration(family, None);
        registration.collision = CollisionProfile {
            coarse_radius: radius,
            horizontal_radius: radius,
            lower_extent: 0,
            upper_extent: 0,
            half_length: radius,
            half_width: radius,
        };
        registration.upper_extent = 0;
        sim.register_object_type(object_id, registration);
    }

    let mut sim = Sim::new();
    let mut services = flat_flight_services();
    // Put the ground high enough that entering the terrain chain would
    // certainly run its escape writer. A correct obstruction bypass never
    // samples this terrain or consumes that draw.
    services.terrain_height = Box::new(|_, _| 2_200_000);
    sim.flight = Some(services);
    spawn_player(&mut sim);
    if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
        player.x = -500 * 87_381;
        player.z = 500 * 87_381;
    }

    // The other parked HIND is lower in x and must not be reached before
    // the forward hangar candidate.
    let mut object13 = npc_helicopter(24, 0xb3);
    object13.x = 869_531_653;
    object13.z = 817_102_845;
    object13.alt = 2_397_665;
    let object13_id = sim.objects.spawn(object13);
    register_radius(&mut sim, object13_id, MoveFamily::Aircraft, 3_488_779);

    let mut hangar = rocket(0, 0);
    hangar.behavior = Behavior::Structure;
    hangar.unit = Some(cg_mission::UnitRef(23));
    hangar.flags = 0x43;
    hangar.x = 878_968_831;
    hangar.z = 802_291_711;
    hangar.alt = 1_175_136;
    hangar.hull = 10_000;
    let hangar_id = sim.objects.spawn(hangar);
    register_radius(&mut sim, hangar_id, MoveFamily::Other, 4_849_649);

    let mut object21 = npc_helicopter(24, 0xb3);
    object21.x = 877_920_308;
    object21.z = 817_102_831;
    object21.alt = 2_336_833;
    object21.vx = 31;
    object21.vz = -8;
    object21.vy = -4_527;
    let object21_id = sim.objects.spawn(object21);
    register_radius(&mut sim, object21_id, MoveFamily::Aircraft, 3_488_779);
    sim.configure_aircraft(object21_id, "helo", 0, 0xf1);

    // Prime the shared x-sort neighbor table on a rebuild tick; the phase
    // jump below lands mid-window where the scan reads the stale table.
    sim.step(&SimInputs::default());
    set_ground_phase(&mut sim, object21_id.index, 0);
    sim.step(&SimInputs::default());

    let controls = sim.aircraft_ai_state(object21_id).unwrap().controls;
    assert_eq!(controls.bytes[3], 0xff, "the forward x-ring scan hits the HANGAR2D");
    assert_eq!(
        [controls.bytes[0], controls.bytes[1], controls.bytes[2]],
        [0, 0, 0],
        "at/above the victim the oracle jumps to 004598af before terrain escape can write noise"
    );
}

#[test]
fn wingman_follow_and_engage_acquires_scanned_target_and_fires() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        // The oracle suppresses WING fire while the leader is closer
        // than 0x355548 horizontal units; park the player well outside
        // that radius so the engagement can proceed.
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 100 * 87_381;
        player_object.x = -2000 * 87_381;
        player_object.z = 2000 * 87_381;
    }
    let mut target_object = ground_vehicle(15, 0x43);
    target_object.x = 120 * 87_381;
    target_object.z = -180 * 87_381;
    target_object.alt = 95 * 87_381;
    target_object.hull = 10_000;
    let target = sim.objects.spawn(target_object);
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    sim.post_wingman_order(1);
    for _ in 0..600 {
        sim.step(&SimInputs::default());
    }

    let state = sim.aircraft_ai_state(wing).unwrap();
    assert_eq!(sim.last_wingman_command, 1);
    assert_eq!(
        state.target,
        Some(target),
        "the autonomous scan retains the only visible enemy"
    );
    let bullets = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| object.behavior == Behavior::Bullet)
        .count();
    assert!(
        bullets > 0,
        "WING fire-control burst reaches the shared cannon constructor"
    );
}

/// Oracle 0045c2ce..0045c2e1 / 0045c337..0045c346: a player-handoff target
/// skips the validation conjunction's line-of-sight test, so the oracle
/// rechecks LOS at every fire request instead. A handoff target without
/// line of sight must never draw fire even though the forced engagement
/// keeps the target lane pinned.
#[test]
fn wingman_handoff_fire_is_suppressed_without_line_of_sight() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        // Outside the 0x355548 leader-proximity suppression radius so only
        // the fire-time LOS recheck is under test.
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 100 * 87_381;
        player_object.x = -2000 * 87_381;
        player_object.z = 2000 * 87_381;
    }
    let mut target_object = ground_vehicle(15, 0x43);
    target_object.x = 120 * 87_381;
    target_object.z = -180 * 87_381;
    // Buried far below the flat zero terrain: the sight ray from the
    // wingman's altitude crosses the terrain plane long before reaching
    // the target, so every fire-time LOS evaluation fails.
    target_object.alt = -200 * 87_381;
    target_object.hull = 10_000;
    let target = sim.objects.spawn(target_object);
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    sim.wingman_handoff_target = i64::from(target.index);
    for _ in 0..600 {
        sim.step(&SimInputs::default());
    }

    let state = sim.aircraft_ai_state(wing).unwrap();
    assert_eq!(
        state.target,
        Some(target),
        "the handoff pins the target lane regardless of visibility"
    );
    let bullets = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| object.behavior == Behavior::Bullet)
        .count();
    assert_eq!(
        bullets, 0,
        "oracle fire-time LOS recheck suppresses every shot at the unsighted handoff target"
    );
}

#[test]
fn wingman_hold_and_rtb_orders_update_oracle_destinations() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.x = 11 * 87_381;
    wing_object.z = -13 * 87_381;
    wing_object.alt = 100 * 87_381;
    let initial_pos = (wing_object.x, wing_object.z);
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);
    let base = sim.wingman_base_goal;
    assert_eq!(base, initial_pos, "spawn hook copies initial x/z");

    sim.post_wingman_order(7);
    for _ in 0..96 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.last_wingman_command, 7);
    let drift_x = (sim.wingman_command_goal.0 - base.0).abs();
    let drift_z = (sim.wingman_command_goal.1 - base.1).abs();
    assert!(
            drift_x < 10 * 87_381 && drift_z < 10 * 87_381,
            "hold position freezes the object's then-current x/z, allowing only pre-consumption drift: {drift_x}/{drift_z}"
        );

    {
        let wing_mut = sim.objects.get_mut(wing).unwrap();
        wing_mut.x += 200 * 87_381;
    }
    sim.post_wingman_order(8);
    for _ in 0..96 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.last_wingman_command, 8);
    assert_eq!(
        sim.wingman_base_goal, base,
        "return-to-base continues to use the spawn destination"
    );
}

/// Mission-5-shaped regression: no order is ever posted, yet the oracle
/// scan still runs on every targetless decision pass. The mission-init
/// command is one, which uses the unbiased default scan entry; it is not
/// weapons-hold. The wingman must acquire the visible enemy on its own
/// instead of merely trailing the player down the waypoint line.
#[test]
fn wingman_without_orders_auto_engages_visible_enemy() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 100 * 87_381;
        player_object.x = -2000 * 87_381;
        player_object.z = 2000 * 87_381;
    }
    let mut target_object = ground_vehicle(15, 0x43);
    target_object.x = 150 * 87_381;
    target_object.z = -150 * 87_381;
    target_object.alt = 95 * 87_381;
    target_object.hull = 10_000;
    let target = sim.objects.spawn(target_object);
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 0, 0x31);

    for _ in 0..64 {
        sim.step(&SimInputs::default());
    }

    assert_eq!(
        sim.last_wingman_command, 1,
        "no order was posted after oracle mission initialization"
    );
    assert_eq!(
        sim.aircraft_ai_state(wing).unwrap().target,
        Some(target),
        "the unbiased 00450302 scan entry retains targets without any posted order"
    );
}

/// With no enemies and no orders the targetless branch steers toward
/// the continuously recomputed leader echelon point - not along the
/// compiled mission route. A compiled waypoint sitting exactly on the
/// wingman's nose must therefore produce no waypoint capture and no
/// route advance, while the control bytes carry the oracle's speed
/// word pair.
#[test]
fn wingman_targetless_steers_echelon_not_compiled_route() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 100 * 87_381;
        player_object.x = 500 * 87_381;
        player_object.z = 500 * 87_381;
    }
    // Compiled route point far off the echelon bearing: the oracle WING
    // tick contains no route-following logic at all.
    sim.npc_waypoints
        .push((b'h', vec![(-9000 * 87_381, -9000 * 87_381)]));
    let mut wing_object = fixed_wing(8, 0xb3);
    wing_object.alt = 100 * 87_381;
    let wing = sim.objects.spawn(wing_object);
    sim.register_wingman_object(wing);
    sim.configure_aircraft(wing, "wing", 10, 0x31);
    set_ground_phase(&mut sim, wing.index, 16);

    sim.step(&SimInputs::default());

    let state = sim.aircraft_ai_state(wing).unwrap();
    assert_eq!(state.route, 10, "WING never consumes compiled route links");
    assert!(
        matches!(state.controls.bytes[1], 0xeb | 0xd5),
        "navigation writes the oracle pitch/speed low byte, got {:#x}",
        state.controls.bytes[1]
    );
    assert_eq!(
        state.controls.bytes[3], 0x87,
        "the WING-specific ×32 clear-descent probe overrides the navigation speed byte"
    );
}

    /// Order 6 with a visible threat that is not attacking the player
    /// retains no fire-control target but steers the intercept branch: the
    /// fast speed word pair 0xd5/0xe6 toward the threat centroid.
    #[test]
    fn wingman_cover_me_paves_toward_threat_centroid() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.alt = 100 * 87_381;
            player_object.x = 3000 * 87_381;
            player_object.z = 3000 * 87_381;
        }
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.alt = 100 * 87_381;
        let wing = sim.objects.spawn(wing_object);
        sim.register_wingman_object(wing);
        sim.configure_aircraft(wing, "wing", 0, 0x31);

        // Accept the order before the threat appears so no earlier
        // command-zero scan can retain it first.
        sim.post_wingman_order(6);
        for _ in 0..24 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(sim.last_wingman_command, 6);
        let mut target_object = ground_vehicle(15, 0x43);
        target_object.x = 300 * 87_381;
        target_object.z = -400 * 87_381;
        target_object.alt = 95 * 87_381;
        target_object.hull = 10_000;
        sim.objects.spawn(target_object);
        for _ in 0..32 {
            sim.step(&SimInputs::default());
        }

        let state = sim.aircraft_ai_state(wing).unwrap();
        assert_eq!(state.target, None, "non-player-attacking threats are not retained under cover-me");
        assert_eq!(
            (state.controls.bytes[1], state.controls.bytes[3]),
            (0xd5, 0xe6),
            "intercept steering uses the fast speed word pair"
        );
    }

    /// Order 2/3 scan entries bias the threat ranking by target class:
    /// engage-air retains a bit-0x10-set target, engage-ground does not.
    #[test]
    fn wingman_engage_air_rejects_ground_class_target() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.objects.get_mut(player).unwrap().x = -2000 * 87_381;
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.alt = 100 * 87_381;
        let wing = sim.objects.spawn(wing_object);
        sim.register_wingman_object(wing);
        sim.configure_aircraft(wing, "wing", 0, 0x31);

        // Accept the engage-air order before the ground threat exists so
        // no command-zero scan pass can retain it ahead of the order.
        sim.post_wingman_order(2);
        for _ in 0..24 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(sim.last_wingman_command, 2);
        let mut target_object = ground_vehicle(15, 0x43);
        target_object.x = 100 * 87_381;
        target_object.z = -100 * 87_381;
        target_object.alt = 95 * 87_381;
        target_object.hull = 10_000;
        sim.objects.spawn(target_object);
        for _ in 0..32 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(
            sim.aircraft_ai_state(wing).unwrap().target,
            None,
            "order 2 retains only bit-0x10-set air-class targets"
        );

        sim.post_wingman_order(3);
        for _ in 0..48 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.aircraft_ai_state(wing).unwrap().target.is_some(),
            "order 3 retains the bit-0x10-clear ground target"
        );
    }

    #[test]
    fn wing_pos_loader_overwrite_preserves_control_and_applies_ammo_seed() {
        let mut sim = Sim::new();
        let wing = sim.objects.spawn(fixed_wing(8, 0xb3));
        sim.configure_aircraft(wing, "wing", 0, 0xff);
        let state = sim.aircraft_ai_state(wing).unwrap();
        assert_eq!(state.control, 0xff, "loader 00437b19 overwrites the hook-mutated control lane with POS byte 3 verbatim");
        assert_eq!(state.ammo, cg_mission::WING_SECONDARY_AMMO);
    }

    #[test]
    fn player_class5_handoff_consumes_quantum_and_wing_retains_valid_target() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        // Keep the leader outside the byte-decoded expanded obstruction
        // cube; that scan correctly precedes handoff consumption in WING.
        if let Some(player) = sim.player.and_then(|object_id| sim.objects.get_mut(object_id)) {
            player.x = -500 * 87_381;
            player.z = 500 * 87_381;
        }
        let mut target_object = ground_vehicle(15, 0x43);
        target_object.x = 120 * 87_381;
        target_object.z = -120 * 87_381;
        target_object.hull = 10_000;
        let target = sim.objects.spawn(target_object);
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.alt = 100 * 87_381;
        let wing = sim.objects.spawn(wing_object);
        sim.register_wingman_object(wing);
        sim.configure_aircraft(wing, "wing", 0, 0x31);
        sim.current_target = Some(target);
        let wingmen_before = sim.weapons.wingmen;

        let frame = crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 1, 0, 0, 5]);
        sim.step(&SimInputs { oracle_control: Some(frame), ..SimInputs::default() });
        assert_eq!(sim.fire_quanta, 0, "class 5 consumes one common fire quantum");
        assert_eq!(sim.weapons.wingmen, wingmen_before, "handoff consumes no wingman ammunition");
        assert_eq!(sim.wingman_handoff_target, i64::from(target.index));
        assert_eq!(sim.radio_message_countdown, WINGMAN_HANDOFF_REPORT_TICKS);
        assert_eq!(
            sim.drain_direct_voice_events(),
            vec![DirectVoiceEvent::WingmanHandoffAcknowledge],
            "an eligible handoff emits the wing061 acknowledgement report"
        );

        for _ in 0..32 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(sim.aircraft_ai_state(wing).unwrap().target, Some(target));
        assert_eq!(
            sim.wingman_handoff_target,
            i64::from(target.index),
            "a valid handoff remains latched for HUD LINK ACTIVE until target bits become invalid"
        );
    }

    #[test]
    fn class5_rejections_still_assign_previous_handoff_in_oracle_order() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let target_a = sim.objects.spawn(ground_vehicle(15, 0x43));
        let target_b = sim.objects.spawn(ground_vehicle(16, 0x43));
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.hull = 0;
        let wing = sim.objects.spawn(wing_object);
        sim.register_wingman_object(wing);

        // Dead-wingman rejection happens after the global assignment. The
        // target consequently becomes "same as previous" without a report.
        sim.current_target = Some(target_a);
        sim.step(&SimInputs {
            trigger_events: 1,
            weapon_select: Some(WeaponSlot::Wingman),
            ..SimInputs::default()
        });
        assert_eq!(sim.wingman_handoff_target, i64::from(target_a.index));
        assert_eq!(sim.radio_message_countdown, 0);
        assert!(sim.drain_direct_voice_events().is_empty());

        // The shared nonzero radio lane is decremented before the branch and
        // then blocks only the acknowledgement write/report, not assignment.
        sim.objects.get_mut(wing).unwrap().hull = 30;
        sim.radio_message_countdown = 4;
        sim.current_target = Some(target_b);
        sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
        assert_eq!(sim.wingman_handoff_target, i64::from(target_b.index));
        assert_eq!(sim.radio_message_countdown, 3);
        assert!(sim.drain_direct_voice_events().is_empty());

        // A repeated target fails the first inequality before assignment.
        sim.radio_message_countdown = 0;
        sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
        assert_eq!(sim.radio_message_countdown, 0);
        assert!(sim.drain_direct_voice_events().is_empty());

        // Targeting the wingman itself also assigns first, then rejects the
        // acknowledgement through the self-target test.
        sim.current_target = Some(wing);
        sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
        assert_eq!(sim.wingman_handoff_target, i64::from(wing.index));
        assert_eq!(sim.radio_message_countdown, 0);
        assert!(sim.drain_direct_voice_events().is_empty());
    }

    #[test]
    fn semantic_wingman_order_input_posts_oracle_command_mailbox() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let wing = sim.objects.spawn(fixed_wing(8, 0xb3));
        sim.register_wingman_object(wing);
        sim.configure_aircraft(wing, "wing", 0, 0x31);

        sim.step(&SimInputs { wingman_order: Some(6), ..SimInputs::default() });
        for _ in 0..20 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(sim.last_wingman_order(), 6);
    }

    #[test]
    fn wingman_team_state_tracks_registration_and_hitpoints() {
        let mut sim = Sim::new();
        assert_eq!(sim.wingman_team_state(), WingmanTeamState::Unavailable);
        assert_eq!(sim.registered_wingman_count(), 0);
        let wing = sim.objects.spawn(fixed_wing(8, 0xb3));
        sim.register_wingman_object(wing);
        assert_eq!(sim.registered_wingman_count(), 1);
        assert_eq!(sim.wingman_team_state(), WingmanTeamState::Active);
        sim.objects.get_mut(wing).unwrap().hull = 0;
        assert_eq!(sim.wingman_team_state(), WingmanTeamState::Down);
    }

    #[test]
    fn wing_gear_rail_accepts_endpoint_and_ground_contact_suppresses_motion() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.alt = 100 * 87_381;
        let wing = sim.objects.spawn(wing_object);
        sim.configure_aircraft(wing, "wing", 0, 0x31);
        let mut state = sim.aircraft_ai_state(wing).unwrap();
        let mut object = sim.objects.get(wing).unwrap().clone();
        state.controls.request_gear_pulse();
        // Spawned WINGs latch the retraction direction (DAT_004a3580 ^= 4);
        // this endpoint probe needs the extension direction instead.
        state.gear_reversing = false;
        object.dynamics.gear_channel = AIR_ROTOR_RAIL_MAX as i32 - AIR_GEAR_RAIL_STEP;
        sim.integrate_npc_helicopter(wing.index, &mut object, &mut state, 0, 0);
        assert_eq!(object.dynamics.gear_channel as u32, AIR_ROTOR_RAIL_MAX, "WING endpoint comparison is inclusive JBE");
        let expected_high = ((0x0007_7ffdu64 * u64::from(object.dynamics.gear_channel as u32)) >> 32) as u32;
        assert_eq!(
            object.dynamics.gear_offset,
            expected_high.wrapping_add(0x000b_fffd).wrapping_neg() as i32,
            "rail travel rewrites the WING lower collision extent"
        );

        state.controls.request_gear_pulse();
        object.dynamics.ground_contact_prev = true;
        let rail = object.dynamics.gear_channel;
        sim.integrate_npc_helicopter(wing.index, &mut object, &mut state, 0, 0);
        assert_eq!(object.dynamics.gear_channel, rail, "ground contact suppresses WING gear travel");
        assert_eq!(state.controls.bytes[6] & 0x01, 0, "ground contact clears the gear actuator request");
    }

    #[test]
    fn npc_helo_zero_route_without_target_remains_parked_but_writes_fallback() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut helo_object = npc_helicopter(7, 0x43);
        helo_object.alt = 50 * 87_381;
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 0, 0x30);
        set_ground_phase(&mut sim, helo.index, 16);

        sim.step(&SimInputs::default());

        let state = sim.aircraft_ai_state(helo).unwrap();
        assert_eq!(state.controls.bytes[6] & 0x02, 0, "fallback does not arm the rotor actuator");
        assert_eq!(state.controls.bytes[0], 0);
        assert_eq!(state.controls.bytes[1], 0xf1);
        assert_eq!(state.controls.bytes[2], 0xfb);
        assert_eq!(state.controls.bytes[3], 0xcd);
        assert_eq!(sim.objects.get(helo).unwrap().dynamics.rotor_rail, 0);
    }

    #[test]
    fn npc_helo_route_arms_rotor_and_uses_object_phased_decision_cadence() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        sim.npc_waypoints.push((b'k', vec![(0, -1000 * 87_381)]));
        let mut helo_object = npc_helicopter(7, 0x43);
        // Cruise above the terrain-avoidance margins so the route bytes are
        // not overridden by the escape writer on flat terrain.
        helo_object.alt = 30 * 87_381;
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 100, 0);

        sim.tick = 30; // unphased oracle cell is 31, so index zero is not a 16-tick quantum
        sim.step(&SimInputs::default());
        assert_eq!(sim.aircraft_ai_state(helo).unwrap().controls.bytes[6] & 0x02, 0);
        assert_eq!(sim.objects.get(helo).unwrap().dynamics.rotor_rail, 0);

        set_ground_phase(&mut sim, helo.index, 16);
        sim.step(&SimInputs::default());
        let state = sim.aircraft_ai_state(helo).unwrap();
        assert_ne!(state.controls.bytes[6] & 0x02, 0, "nonzero route arms rotor spool");
        assert_eq!(state.controls.bytes[1], AIR_ROUTE_PITCH);
        assert_eq!(state.controls.bytes[3], AIR_ROUTE_COLLECTIVE);
        assert_eq!(sim.objects.get(helo).unwrap().dynamics.rotor_rail, AIR_ROTOR_RAIL_STEP);
    }

    #[test]
    fn npc_helo_route_roll_shift_precedes_byte_truncation() {
        let mut sim = Sim::new();
        sim.npc_waypoints.push((b'k', vec![(0, -1000 * 87_381)]));
        let mut object = npc_helicopter(7, 0x43);
        // Bearing zero minus this yaw yields quantized command q == -128.
        // Pedal truncates to 0x80, but roll must derive from full-width
        // +128 before truncation: +16, not sign-extended -16.
        object.yaw = 0x8080_0000;
        let mut state = AircraftAiState::new(AircraftMoveVerb::Helo, 100, 0);
        sim.aircraft_route_control(0, &object, &mut state);
        assert_eq!(state.controls.bytes[2], 0x80);
        assert_eq!(state.controls.bytes[0], 16);
    }

    #[test]
    fn chin_verb_registers_rotor_state_with_retuned_fallback_collective() {
        let mut sim = Sim::new();
        let chin = sim.objects.spawn(npc_helicopter(7, 0x43));
        sim.configure_aircraft(chin, "CHIN", 0, 0);
        let mut state = sim
            .aircraft_ai_state(chin)
            .expect("CHIN objects own helicopter AI state");
        assert_eq!(state.move_verb, AircraftMoveVerb::Chin);
        // Spec §5.2: the no-route fallback collective is 0xfa for CHIN
        // versus HELO's 0xcd.
        let object = sim.objects.get(chin).cloned().unwrap();
        sim.aircraft_route_control(chin.index, &object, &mut state);
        assert_eq!(state.controls.bytes[3], 0xfa);
    }

    #[test]
    fn npc_helo_attitude_cyclic_oracle_signs_match_helo_tick_bytes() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut object = npc_helicopter(7, 0x43);
        object.alt = 100 * 87_381;
        object.dynamics.ground_contact_prev = false;
        let mut state = AircraftAiState::new(AircraftMoveVerb::Helo, 0, 0);
        state.controls.bytes[0] = 1;
        state.controls.bytes[1] = 1;
        sim.integrate_npc_helicopter(0, &mut object, &mut state, 0, 0);
        assert!((object.roll as i32) < 0, "positive roll cyclic subtracts into negative roll");
        assert!(
            (object.pitch as i32) > 0,
            "oracle HELO bytes 0x4598d2..0x4598e6 ADD the scaled pitch input into positive pitch"
        );
    }

    #[test]
    fn npc_helo_hold_fire_scan_latches_awareness_without_target_or_spool() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.objects.get_mut(player).unwrap().z = -200 * 87_381;
        let helo = sim.objects.spawn(npc_helicopter(7, 0x43));
        sim.configure_aircraft(helo, "helo", 0, 0x39);
        set_ground_phase(&mut sim, helo.index, 16);

        sim.step(&SimInputs::default());

        let state = sim.aircraft_ai_state(helo).unwrap();
        assert_eq!(state.target, None);
        assert_eq!(state.controls.bytes[6] & 0x02, 0, "hold-fire acquisition does not retain a fire target");
        assert_eq!(sim.unit_scan_state[7], 1);
        assert_ne!(sim.relational_bits[7] & (1u64 << 15), 0);
    }

    #[test]
    fn npc_helo_valid_target_arms_rotor_and_engagement_control() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.z = -300 * 87_381;
            player_object.alt = 50 * 87_381;
        }
        let mut helo_object = npc_helicopter(7, 0x43);
        helo_object.alt = 50 * 87_381;
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 0, 0x31);
        let key = object_key(helo.index, helo.generation);
        sim.helicopter_ai.get_mut(&key).unwrap().target = Some(player);
        set_ground_phase(&mut sim, helo.index, 16);

        sim.step(&SimInputs::default());

        let state = sim.aircraft_ai_state(helo).unwrap();
        assert_eq!(state.target, Some(player));
        assert_ne!(state.controls.bytes[6] & 0x02, 0, "valid target arms rotor spool");
        assert_eq!(state.controls.bytes[3], AIR_ENGAGEMENT_COLLECTIVE);
        assert_eq!(sim.objects.get(helo).unwrap().dynamics.rotor_rail, AIR_ROTOR_RAIL_STEP);
    }

    #[test]
    fn npc_helo_target_acquisition_then_validation_starts_rotor_without_route() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.z = -200 * 87_381;
            player_object.alt = 50 * 87_381;
        }
        let mut helo_object = npc_helicopter(7, 0x43);
        helo_object.alt = 50 * 87_381;
        let helo = sim.objects.spawn(helo_object);
        // C1M3-style byte: finite ammunition and slow cadence, no hold-fire.
        sim.configure_aircraft(helo, "helo", 0, 0x30);

        set_ground_phase(&mut sim, helo.index, 16);
        sim.step(&SimInputs::default());
        assert_eq!(sim.aircraft_ai_state(helo).unwrap().target, Some(player));
        assert_eq!(
            sim.objects.get(helo).unwrap().dynamics.rotor_rail,
            0,
            "the acquisition pass itself skips engagement control in the oracle"
        );

        set_ground_phase(&mut sim, helo.index, 32);
        sim.step(&SimInputs::default());
        assert_ne!(
            sim.aircraft_ai_state(helo).unwrap().controls.bytes[6] & 0x02,
            0,
            "the following validation/engagement pass starts the rotor"
        );
        assert_eq!(sim.objects.get(helo).unwrap().dynamics.rotor_rail, AIR_ROTOR_RAIL_STEP);
    }

    #[test]
    fn rout_and_setai_effects_drive_aircraft_state() {
        let mut sim = Sim::new();
        let helo = sim.objects.spawn(npc_helicopter(7, 0x43));
        sim.configure_aircraft(helo, "helo", 0, 0);
        sim.apply_effect(Effect::Route { unit: UnitRef(7), route: 101 });
        sim.apply_effect(Effect::SetAi { unit: UnitRef(7), ai: 0x31 });
        let state = sim.aircraft_ai_state(helo).unwrap();
        assert_eq!(state.route, 101);
        assert_eq!(state.control, 0x31);
    }

    #[test]
    fn npc_airp_verb_registers_and_route_spins_up_thrust_rail() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut airp_object = fixed_wing(7, 0x43);
        // Start above the +0x1aaaa4 lookahead margin so the escape maneuver
        // cannot rewrite the route-following collective on flat terrain.
        airp_object.alt = 200 * 87_381;
        airp_object.dynamics.ground_contact_prev = false;
        let airp = sim.objects.spawn(airp_object);
        sim.configure_aircraft(airp, "airp", 5, 0);
        assert_eq!(
            sim.aircraft_ai_state(airp).unwrap().move_verb,
            AircraftMoveVerb::Airp
        );
        set_ground_phase(&mut sim, airp.index, 16);

        sim.step(&SimInputs::default());

        let state = sim.aircraft_ai_state(airp).unwrap();
        assert_ne!(
            state.controls.bytes[6] & 0x02,
            0,
            "nonzero route with a stopped rail requests actuator bit 2"
        );
        assert_eq!(state.controls.bytes[3], AIRP_ROUTE_COLLECTIVE);
        assert_eq!(
            sim.objects.get(airp).unwrap().dynamics.rotor_rail,
            AIR_ROTOR_RAIL_STEP
        );
    }

    #[test]
    fn npc_airp_route_free_decision_writes_cruise_bytes() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut airp_object = fixed_wing(7, 0x43);
        airp_object.alt = 200 * 87_381;
        airp_object.dynamics.ground_contact_prev = false;
        let airp = sim.objects.spawn(airp_object);
        sim.configure_aircraft(airp, "airp", 0, 0);
        set_ground_phase(&mut sim, airp.index, 16);

        sim.step(&SimInputs::default());

        // 0x45d2ee..0x45d30f: no route and no scan target produces the
        // fixed cruise quad e7/00/ee/c3.
        let state = sim.aircraft_ai_state(airp).unwrap();
        assert_eq!(state.controls.bytes[0], 0xe7);
        assert_eq!(state.controls.bytes[1], 0);
        assert_eq!(state.controls.bytes[2], 0xee);
        assert_eq!(state.controls.bytes[3], 0xc3);
    }

    #[test]
    fn npc_helo_spools_rotor_and_lifts_off_contact_plane() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        sim.npc_waypoints.push((b'k', vec![(0, -1000 * 87_381)]));
        let mut helo_object = npc_helicopter(7, 0x43);
        // Fallback aircraft lower extent is -12 ft, so terrain contact for a
        // centre-origin hull on flat zero terrain is +12 ft.
        helo_object.alt = 12 * 87_381;
        helo_object.dynamics.ground_contact_prev = true;
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 100, 0);
        set_ground_phase(&mut sim, helo.index, 16);

        for _ in 0..560 {
            sim.step(&SimInputs::default());
        }

        let object = sim.objects.get(helo).unwrap();
        assert_eq!(object.dynamics.rotor_rail, AIR_ROTOR_RAIL_MAX as i32);
        assert!(
            object.alt > 13 * 87_381,
            "rotor lift escapes the one-tick-delayed contact plane, altitude {:#x}",
            object.alt
        );
        println!("helo pos x={:#x} z={:#x} alt={:#x} vel x={:#x} z={:#x} pitch={:#x} yaw={:#x}", object.x, object.z, object.alt, object.vx, object.vz, object.pitch, object.yaw);
    }

    /// Oracle bytes 0x4598d2..0x4598e6 add the scaled cyclic pitch byte into
    /// the pitch attitude. The negative cruise pitch command 0xec therefore
    /// pitches the airframe nose-down and the lift vector's longitudinal
    /// component accelerates the helicopter toward its route waypoint rather
    /// than away from it. Regression: an earlier sign inversion made every
    /// routed helicopter accelerate backwards and never close on its chain.
    #[test]
    fn npc_helo_route_flight_closes_on_waypoint() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        sim.npc_waypoints.push((b'k', vec![(0, -2000 * 87_381)]));
        let mut helo_object = npc_helicopter(7, 0x43);
        // Start already airborne above the terrain-avoidance margins so the
        // cruise pitch byte survives the escape writer on flat terrain.
        helo_object.alt = 200 * 87_381;
        helo_object.dynamics.ground_contact_prev = false;
        helo_object.dynamics.rotor_rail = AIR_ROTOR_RAIL_MAX as i32;
        let (start_x, start_z) = (helo_object.x, helo_object.z);
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 100, 0);
        set_ground_phase(&mut sim, helo.index, 16);

        let start_range = oracle_ground_distance(0 - start_x, -2000 * 87_381 - start_z);
        let mut min_range = start_range;
        for _ in 0..600 {
            sim.step(&SimInputs::default());
            let object = sim.objects.get(helo).unwrap();
            let range = oracle_ground_distance(0 - object.x, -2000 * 87_381 - object.z);
            min_range = min_range.min(range);
        }
        let object = sim.objects.get(helo).unwrap();
        let final_range = oracle_ground_distance(0 - object.x, -2000 * 87_381 - object.z);
        println!("route close start {start_range:#x} min {min_range:#x} final {final_range:#x} pos ({:#x},{:#x})", object.x, object.z);
        assert!(
            object.z < -100 * 87_381,
            "routed helicopter travels toward the negative-z waypoint rather than backwards, z {:#x}",
            object.z
        );
        assert!(
            min_range < start_range,
            "routed helicopter closes distance to its waypoint: start {start_range:#x} min {min_range:#x}"
        );
    }

    /// The capture threshold 0x029aaa04 (500 oracle feet) advances the
    /// compiled chain through the remap table; a single-entry looping group
    /// returns to its base waypoint.
    #[test]
    fn npc_helo_route_capture_advances_compiled_chain() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        // K2 is 1500 ft past K1, far outside the capture radius, so the
        // chain advance sticks at compiled ordinal 101 instead of cascading.
        sim.npc_waypoints.push((b'k', vec![(0, -100 * 87_381), (0, -1600 * 87_381)]));
        let mut helo_object = npc_helicopter(7, 0x43);
        helo_object.alt = 200 * 87_381;
        helo_object.dynamics.rotor_rail = AIR_ROTOR_RAIL_MAX as i32;
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 100, 0);
        set_ground_phase(&mut sim, helo.index, 16);

        for _ in 0..32 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(
            sim.aircraft_ai_state(helo).unwrap().route,
            101,
            "spawn already inside the 500ft capture radius of K1 advances to compiled K2"
        );
    }

    #[test]
    fn npc_helo_finite_ammo_bit_controls_accounting_not_permission() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let object = npc_helicopter(7, 0x43);

        let mut finite = AircraftAiState::new(AircraftMoveVerb::Helo, 0, 0x20);
        finite.controls.bytes[4] = 1;
        finite.controls.bytes[7] = 1;
        let before = finite.ammo[0];
        assert!(sim.aircraft_weapon_spawn(0, &object, &mut finite, &[]).is_some());
        assert_eq!(finite.ammo[0], before - 1, "set bit 0x20 decrements finite ammunition");

        let mut infinite = AircraftAiState::new(AircraftMoveVerb::Helo, 0, 0);
        infinite.controls.bytes[4] = 1;
        infinite.controls.bytes[7] = 1;
        infinite.ammo[0] = 0;
        assert!(
            sim.aircraft_weapon_spawn(0, &object, &mut infinite, &[]).is_some(),
            "clear bit 0x20 is infinite ammunition, not denial"
        );
        assert_eq!(infinite.ammo[0], 0);
    }

    #[test]
    fn parked_npc_helicopter_with_unstarted_rotor_is_inert() {
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: None,
        });
        let mut parked = rocket(0, 0);
        parked.behavior = Behavior::Helicopter;
        parked.alt = 1000;
        parked.dynamics.rotor_moving = false;
        parked.dynamics.rotor_rail = 0;
        let parked_id = sim.objects.spawn(parked);
        for _ in 0..8 {
            sim.step(&SimInputs::default());
        }
        let object = sim.objects.get(parked_id).unwrap();
        assert_eq!(object.alt, 1000, "unstarted NPC rotor does not enter gravity-only player flight");
        assert_eq!(object.dynamics.rotor_angle, 0, "stopped rotor does not animate");
        assert_eq!(object.dynamics.rotor_out, 0);
    }

    #[test]
    fn translational_runaway_reproduction() {
        // Reproduction harness: hover at altitude, hold forward cyclic for
        // 120 ticks, release, then integrate 600 ticks. Print velocity and
        // airspeed trace to detect runaway acceleration.
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: None,
        });
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.alt = 500 * 87_381;
            player_object.dynamics.rotor_rail = 0x4000_0000;
            player_object.dynamics.rotor_out = 0x4000_0000;
            player_object.dynamics.target = player_object.alt as i32;
            player_object.dynamics.agl = player_object.alt as i32;
            player_object.dynamics.agl_prev = player_object.alt as i32;
            player_object.dynamics.agl_prev2 = player_object.alt as i32;
        }
        let forward = FlightInput { pitch: 1020, collective: 0x200, ..FlightInput::default() };
        let hover = FlightInput { collective: 0x200, ..FlightInput::default() };
        let units_per_foot = 0x15555i64;
        let mut peak_speed_after_release = 0i64;
        for tick in 0..1500 {
            let input = if tick < 300 { forward } else { hover };
            sim.step(&SimInputs { flight: input, ..SimInputs::default() });
            let player_object = sim.objects.get(player).unwrap();
            let speed = ((player_object.vx * player_object.vx + player_object.vz * player_object.vz) as f64).sqrt() as i64;
            if tick >= 300 {
                peak_speed_after_release = peak_speed_after_release.max(speed);
            }
            if tick % 30 == 29 {
                println!(
                    "t={} {} vx={} vz={} hspd_ft/s={:.1} pitch={:.2}deg yaw={:.1}deg airspeed={:#x} alt_ft={:.0} ss={:#x}",
                    tick + 1,
                    if tick < 300 { "FWD" } else { "rel" },
                    player_object.vx,
                    player_object.vz,
                    (speed as f64 / units_per_foot as f64) * 60.0,
                    player_object.pitch as i32 as f64 * 360.0 / 4294967296.0,
                    player_object.yaw as i32 as f64 * 360.0 / 4294967296.0,
                    player_object.dynamics.airspeed as u32,
                    player_object.alt as f64 / units_per_foot as f64,
                    player_object.dynamics.sideslip as u32,
                );
            }
        }
        let player_object = sim.objects.get(player).unwrap();
        let final_speed = ((player_object.vx * player_object.vx + player_object.vz * player_object.vz) as f64).sqrt() as i64;
        let final_yaw_deg = player_object.yaw as i32 as f64 * 360.0 / 4294967296.0;
        println!(
            "runaway summary: peak_after_release={} final={} yaw={:.2}deg",
            peak_speed_after_release, final_speed, final_yaw_deg
        );
        assert!(
            final_speed * 4 < peak_speed_after_release,
            "released forward pulse must decay toward trim rather than reaccelerate: peak={} final={}",
            peak_speed_after_release,
            final_speed
        );
        assert!(
            final_yaw_deg.abs() < 2.0,
            "released longitudinal pulse must not enter a weathervane/anti-damping circular divergence: yaw={final_yaw_deg}deg"
        );
    }

/// C2M1 synthetic cluster experiment: four friendly Apaches parked in
/// the exact spawn arrangement - a route-0 pair at x=0x8efffffc /
/// 0x8ea9fffc and a route-10 pair at x=0x8e5dfffc / 0x8dfffffc, all at
/// z=0x841dfffc with control byte 0xa3 on flat terrain. Every pair (and
/// the inner cross-pair B/C) sits inside the expanded Apache-vs-Apache
/// obstruction cube (4*radius = 10957484 units), so the oracle decision
/// order spools the routed pair, climbs it at full collective, and the
/// vertical-separation feedback between the 0xff (at/above victim) and
/// 0x87 (below victim) responses must eventually clear the cube and
/// resume route following. The route-zero pair must never spool: the
/// fallback branch does not arm the rotor actuator.
#[test]
fn c2m1_apache_cluster_routed_pair_escapes_cube_vertically() {
    const APACHE_RADIUS: i64 = 2_739_371;
    const CONTACT_ALT: i64 = 12 * 87_381;
    fn sign_extend(dword: u32) -> i64 {
        i64::from(dword as i32)
    }
    fn register_apache(sim: &mut Sim, object_id: ObjectId) {
        let mut registration = test_registration(MoveFamily::Aircraft, None);
        registration.collision = CollisionProfile {
            coarse_radius: APACHE_RADIUS,
            horizontal_radius: APACHE_RADIUS,
            lower_extent: -12 * 87_381,
            upper_extent: 12 * 87_381,
            half_length: APACHE_RADIUS,
            half_width: APACHE_RADIUS,
        };
        registration.upper_extent = 12 * 87_381;
        sim.register_object_type(object_id, registration);
    }

    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    // One distant group-B waypoint: compiled route 10 is group 1
    // ordinal 0, and group 1 maps to letter 'b'. The capture radius is
    // ~43.7M units, so the waypoint must sit far beyond it.
    sim.npc_waypoints.push((b'b', vec![(0x2000_0000, 0)]));

    let cluster_z = sign_extend(0x841d_fffc);
    let mut object_ids = Vec::new();
    for (x_raw, route) in [
        (0x8eff_fffcu32, 0u8),
        (0x8ea9_fffc, 0),
        (0x8e5d_fffc, 10),
        (0x8dff_fffc, 10),
    ] {
        let mut apache_object = npc_helicopter(7, 0x43);
        apache_object.x = sign_extend(x_raw);
        apache_object.z = cluster_z;
        apache_object.alt = CONTACT_ALT;
        apache_object.dynamics.ground_contact_prev = true;
        let object_id = sim.objects.spawn(apache_object);
        register_apache(&mut sim, object_id);
        sim.configure_aircraft(object_id, "helo", route, 0xa3);
        object_ids.push(object_id);
    }

    for tick in 1..=1200i64 {
        sim.step(&SimInputs::default());
        if tick % 32 == 0 {
            for (slot, object_id) in object_ids.iter().enumerate() {
                let object = sim.objects.get(*object_id).unwrap();
                let state = sim.aircraft_ai_state(*object_id).unwrap();
                println!(
                    "tick {tick} slot{slot} rail={:#x} alt={:#x} vy={} x={:#x} z={:#x} ctrl=[{:#x},{:#x},{:#x},{:#x}] route={}",
                    object.dynamics.rotor_rail as u32,
                    object.alt,
                    object.vy,
                    object.x as u32,
                    object.z as u32,
                    state.controls.bytes[0],
                    state.controls.bytes[1],
                    state.controls.bytes[2],
                    state.controls.bytes[3],
                    state.route,
                );
            }
        }
    }

    let mut separated = Vec::new();
    for (slot, object_id) in object_ids.iter().enumerate() {
        let object = sim.objects.get(*object_id).unwrap();
        let state = sim.aircraft_ai_state(*object_id).unwrap();
        separated.push((slot, object.clone(), state));
    }
    for (slot, object, state) in &separated {
        println!(
            "final slot{slot} rail={:#x} alt={:#x} x={:#x} z={:#x} ctrl1={:#x} ctrl3={:#x} route={}",
            object.dynamics.rotor_rail as u32, object.alt, object.x as u32, object.z as u32,
            state.controls.bytes[1], state.controls.bytes[3], state.route,
        );
    }

    // Route-zero pair: the fallback branch never arms the rotor.
    for slot in [0usize, 1] {
        let (_, object, _) = &separated[slot];
        assert_eq!(
            object.dynamics.rotor_rail, 0,
            "route-zero parked Apache never spools (slot {slot})"
        );
        assert!(
            object.alt <= CONTACT_ALT + 0x15555,
            "route-zero parked Apache stays on the contact plane, alt {:#x}",
            object.alt
        );
    }
    // Routed pair: rotor spooled to maximum, cluster escaped, route
    // following resumed. The escape evidence is threefold: both climbed
    // well off the contact plane, both have the fast-route pitch byte
    // 0xe2 (control 0xa3 bit 0x80) written by a decision pass whose
    // obstruction scan no longer hit, and both are translating
    // horizontally along the route rather than hovering in place.
    for slot in [2usize, 3] {
        let (_, object, state) = &separated[slot];
        assert_eq!(
            object.dynamics.rotor_rail as u32, AIR_ROTOR_RAIL_MAX,
            "routed Apache spools to full rail (slot {slot})"
        );
        assert!(
            object.alt > CONTACT_ALT + 20 * 87_381,
            "routed Apache climbs off the contact plane, alt {:#x} (slot {slot})",
            object.alt
        );
        assert_eq!(
            state.controls.bytes[1], 0xe2,
            "routed Apache resumes fast-route pitch once the scan breaks (slot {slot})"
        );
    }
    let (_, routed_object_2, _) = &separated[2];
    let (_, routed_object_3, _) = &separated[3];
    assert!(
        (routed_object_2.x as u32).wrapping_sub(0x8e5d_fffc) as i32 != 0
            && (routed_object_3.x as u32).wrapping_sub(0x8dff_fffc) as i32 != 0,
        "routed pair translates horizontally along the route instead of hovering in the cube"
    );
    // The vertical-separation feedback between the 0xff (at/above
    // victim) and 0x87 (below victim) responses stacks the pair: one
    // high climber, one low oscillator, split by millions of units.
    let vertical_split = (routed_object_2.alt - routed_object_3.alt).abs();
    assert!(
        vertical_split > 4 * APACHE_RADIUS / 2,
        "the 0xff/0x87 feedback vertically separates the pair, split {vertical_split:#x}"
    );
}
