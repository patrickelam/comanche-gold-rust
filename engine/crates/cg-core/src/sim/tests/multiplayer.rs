use super::*;

// ---- multiplayer stepping (PlayerSlotState + step_multiplayer) ----

/// Spawn one additional player-slot helicopter (oracle low-slot
/// allocator, slots 0..=9) without disturbing the sim's player binding.
fn spawn_mp_slot(sim: &mut Sim, x: i64, z: i64) -> ObjectId {
    spawn_player(sim);
    let player_id = sim.player.unwrap();
    if let Some(player_object) = sim.objects.get_mut(player_id) {
        player_object.x = x;
        player_object.z = z;
        // Pre-spooled rotor - same test shortcut the WING tests use to
        // skip the 60-tick actuator/spool sequence.
        player_object.dynamics.rotor_rail = 0x4000_0000;
    }
    player_id
}

/// Two identical two-slot sims differing only in which lane the host
/// considers local - the two peers' exact relationship in multiplayer
/// stepping.
fn two_player_sim(local_slot: usize) -> (Sim, [ObjectId; 2]) {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let slot0_id = spawn_mp_slot(&mut sim, 0, 0);
    let slot1_id = spawn_mp_slot(&mut sim, 0x8000_000, 0);
    sim.init_player_slots(&[slot0_id, slot1_id], local_slot);
    (sim, [slot0_id, slot1_id])
}

/// Lobby-selected finite stores replace only their own lane, compose
/// with the lobby ammo multiplier and player tuning exactly like the
/// mission-construction path, and become that lane's respawn snapshot.
#[test]
fn multiplayer_slot_loadout_is_lane_local_scaled_and_snapshotted() {
    let (mut sim, _) = two_player_sim(1);
    sim.tuning.player.ammo_percent = 150;
    let baseline = sim.player_slots[0].weapons;
    let stores = cg_mission::LoadoutStores {
        rockets: 10,
        stingers: 4,
        hellfires: 3,
        show_efams: true,
    };
    assert!(sim.set_player_slot_loadout(1, stores, 2.0));

    let lane = &sim.player_slots[1];
    assert_eq!(lane.weapon_capacity.rockets, 30);
    assert_eq!(lane.weapon_capacity.stingers, 12);
    assert_eq!(lane.weapon_capacity.hellfires, 9);
    assert_eq!(lane.weapons.rockets, 30);
    assert_eq!(lane.weapons.stingers, 12);
    assert_eq!(lane.weapons.hellfires, 9);
    assert!(lane.efams);
    assert_eq!(sim.player_slots[0].weapons, baseline);
    assert!(!sim.player_slots[0].efams);
    assert_eq!(sim.weapons.rockets, 30, "local lane installs into the workspace");

    let snapshot = &sim.player_slot_spawn_lanes[1];
    assert_eq!(snapshot.weapon_capacity.rockets, 30);
    assert!(snapshot.efams, "respawn restores the selected EFAMS boundary");
}

/// Full-width aircraft-authored ordnance sources pass through the same
/// oracle capacity/runtime byte split as byte preflight lanes, then become
/// the lane respawn snapshot.
#[test]
fn multiplayer_slot_ordnance_counts_keep_capacity_runtime_split() {
    let (mut sim, _) = two_player_sim(1);
    let baseline = sim.player_slots[0].weapons;
    assert!(sim.set_player_slot_ordnance_counts(
        1,
        crate::OrdnanceLoadout {
            rockets: 300,
            stingers: 12,
            hellfires: 16,
        },
        false,
        1.0,
    ));

    let lane = &sim.player_slots[1];
    assert_eq!(lane.weapon_capacity.rockets, 300);
    assert_eq!(lane.weapons.rockets, 44, "300 truncates through the runtime byte lane");
    assert_eq!(lane.weapon_capacity.stingers, 12);
    assert_eq!(lane.weapons.stingers, 12);
    assert_eq!(lane.weapon_capacity.hellfires, 16);
    assert_eq!(lane.weapons.hellfires, 16);
    assert_eq!(sim.player_slots[0].weapons, baseline);
    assert_eq!(sim.weapon_capacity.rockets, 300, "the local lane installs into the workspace");
    assert_eq!(sim.weapons.rockets, 44);
    assert_eq!(sim.player_slot_spawn_lanes[1].weapon_capacity.rockets, 300);
    assert_eq!(sim.player_slot_spawn_lanes[1].weapons.rockets, 44);
}

/// With Enhanced Hellfires START-enabled, a pilot's custom finite Hellfire
/// count remains in the normal Hellfire lane; the enhancement changes launch
/// guidance rather than loadout order or rearm ownership.
#[test]
fn multiplayer_enhanced_hellfires_keep_custom_loadout_count() {
    let (mut sim, _) = two_player_sim(1);
    sim.enhanced_hellfires = true;
    let stores = cg_mission::LoadoutStores {
        rockets: 0,
        stingers: 0,
        hellfires: 3,
        show_efams: true,
    };
    assert!(sim.set_player_slot_cannon_rounds(1, 0));
    assert!(sim.set_player_slot_loadout(1, stores, 2.0));

    let lane = &sim.player_slots[1];
    assert_eq!(lane.weapon_capacity.hellfires, 6);
    assert_eq!(lane.weapons.hellfires, 6);
    assert_eq!(lane.weapon_capacity.sidewinders, 0);
    assert_eq!(lane.weapons.sidewinders, 0);
    assert_eq!(lane.selected_weapon, crate::WeaponSlot::Hellfires, "a Hellfire-only loadout starts on the Hellfire slot");
    assert_eq!(sim.weapons.hellfires, 6, "the local lane installs into the workspace");
    assert_eq!(sim.player_slot_spawn_lanes[1].weapons.hellfires, 6, "respawn restores the Hellfire loadout");
    assert_eq!(sim.player_slot_spawn_lanes[1].selected_weapon, crate::WeaponSlot::Hellfires);
}

/// Airframe-authored cannon defaults replace only their own lane and become
/// part of that lane's respawn snapshot.
#[test]
fn multiplayer_slot_cannon_rounds_are_lane_local_and_snapshotted() {
    let (mut sim, _) = two_player_sim(1);
    assert!(sim.set_player_slot_cannon_rounds(1, 2000));

    assert_eq!(sim.player_slots[0].weapons.cannon, 500);
    assert_eq!(sim.player_slots[0].weapon_capacity.cannon, 500);
    assert_eq!(sim.player_slots[1].weapons.cannon, 2000);
    assert_eq!(sim.player_slots[1].weapon_capacity.cannon, 2000);
    assert_eq!(sim.weapons.cannon, 2000, "local lane installs into the workspace");
    assert_eq!(sim.player_slot_spawn_lanes[1].weapons.cannon, 2000);
    assert_eq!(sim.player_slot_spawn_lanes[1].weapon_capacity.cannon, 2000);
    assert!(!sim.set_player_slot_cannon_rounds(2, 2000), "missing lanes reject the install");
}

/// Multiplayer player cannon acceptance emits a lane-sourced positional
/// report using that pilot's airframe sound. The firing peer filters this
/// authoritative copy because its flat ownship report already plays; remote
/// peers positionally mix the event. Single-player keeps the oracle's empty
/// constructor-report lane.
#[test]
fn multiplayer_player_cannon_reports_lane_vehicle_sound_with_source() {
    let (mut sim, [slot0_id, _]) = two_player_sim(1);
    assert!(sim.set_player_slot_vehicle(
        0,
        crate::vehicle::VehicleProfile {
            cannon_sound: "GUN.WAV",
            ..crate::vehicle::VehicleProfile::COMANCHE
        },
    ));
    sim.tick = 7;
    let fire_record: [u8; 8] = [0, 0, 0, 0, 0x01, 0, 0x80, 0x80];
    let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    sim.step_multiplayer(&[fire_record, neutral_record]);

    let events = sim.drain_positional_sound_events();
    assert_eq!(events.len(), 1, "only slot 0's accepted cannon shot reports");
    let event = events[0];
    assert_eq!(event.spec.sound_number, 7, "GUN.WAV uses the numbered direct-fire sound");
    assert_eq!(event.spec.range_class, 2);
    assert_eq!(event.source, Some(slot0_id));
    assert!(sim.objects.iter().any(|object| object.behavior == Behavior::Bullet));

    let mut solo = Sim::new();
    solo.flight = Some(flat_flight_services());
    spawn_player(&mut solo);
    solo.weapons.cannon = 500;
    solo.tick = 7;
    solo.step(&SimInputs { trigger: true, trigger_events: 1, ..SimInputs::default() });
    assert!(solo.objects.iter().any(|object| object.behavior == Behavior::Bullet));
    assert!(
        solo.drain_positional_sound_events().is_empty(),
        "single-player keeps the byte-evident player cannon path silent"
    );
}

/// Identical packed control feeds must produce identical digests on
/// both clients even though each sim's workspace holds a different
/// local lane - this is the DESYNC-free property the server protocol
/// depends on.
#[test]
fn multiplayer_swapped_local_slot_is_digest_identical() {
    let (mut sim_a, [sim_a_slot0, sim_a_slot1]) = two_player_sim(0);
    let (mut sim_b, [sim_b_slot0, sim_b_slot1]) = two_player_sim(1);
    assert_eq!(sim_a.digest(), sim_b.digest(), "identical post-init state");
    assert_eq!(sim_a_slot0.index, sim_b_slot0.index, "slot-0 objects share the arena index");
    assert_eq!(sim_a_slot1.index, sim_b_slot1.index, "slot-1 objects share the arena index");

    // Packed oracle control records: byte3 collective, byte4 low nibble
    // fire quanta, byte6 rotor pulse 0x02 / trigger-held 0x80, byte7
    // priority-mode level 0x80 (matching mission-start TM state).
    let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    let rotor_on_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x02, 0x80];
    let climb_record: [u8; 8] = [0, 0, 0, 0xff, 0, 0, 0, 0x80];
    let climb_fire_record: [u8; 8] = [0, 0, 0, 0xff, 0x01, 0, 0x80, 0x80];
    for tick in 0..240 {
        let slot0_record = match tick {
            0 => rotor_on_record,
            1..160 => climb_record,
            _ => climb_fire_record,
        };
        let slot1_record = match tick {
            5 => rotor_on_record,
            6..140 => climb_record,
            _ => neutral_record,
        };
        let controls = [slot0_record, slot1_record];
        sim_a.step_multiplayer(&controls);
        sim_b.step_multiplayer(&controls);
        assert_eq!(
            sim_a.digest(),
            sim_b.digest(),
            "digest divergence at tick {tick}"
        );
    }

    // Both pilots took off from the contact plane.
    for (client_sim, client_ids, client_name) in
        [(&sim_a, [sim_a_slot0, sim_a_slot1], "A"), (&sim_b, [sim_b_slot0, sim_b_slot1], "B")]
    {
        for (slot_index, object_id) in client_ids.iter().enumerate() {
            let player_object = client_sim.objects.get(*object_id).unwrap();
            assert!(
                player_object.alt > 0xe57fc,
                "client {client_name} slot {slot_index} helicopter still on the contact plane, alt {:#x}",
                player_object.alt
            );
        }
    }
    // Slot 0 held the trigger through the fire phase: its lane's cannon
    // rounds dropped and its bullets entered the shared arena where
    // every client (and the remote pilot's own scans) sees them.
    assert!(
        sim_a.player_slots[0].weapons.cannon < 500,
        "slot-0 cannon rounds did not decrement"
    );
    let ordnance_count = |ordnance_sim: &Sim| {
        ordnance_sim
            .objects
            .iter()
            .filter(|object| {
                matches!(
                    object.behavior,
                    Behavior::Bullet
                        | Behavior::Projectile
                        | Behavior::Hellfire
                        | Behavior::Stinger
                )
            })
            .count()
    };
    let projectiles = ordnance_count(&sim_a);
    assert!(projectiles > 0, "slot-0 fire produced no in-world ordnance");
    let projectiles_b = ordnance_count(&sim_b);
    assert_eq!(
        projectiles, projectiles_b,
        "client B does not see the same ordnance set client A spawned"
    );
    // Mutual visibility: each client observes the remote helicopter as a
    // live arena object at the identical position.
    let remote_object = sim_a.objects.get(sim_a_slot1).unwrap();
    let remote_object_b = sim_b.objects.get(sim_b_slot1).unwrap();
    assert_eq!(
        (remote_object.x, remote_object.z, remote_object.alt),
        (remote_object_b.x, remote_object_b.z, remote_object_b.alt),
        "slot-1 helicopter position differs across clients"
    );
    assert!(remote_object.flags & object_flags::GOOD_TEAM_BAD_TARGET != 0, "remote heli keeps the good-team scan bit");
}

/// Manual W cycling drains from each pilot's own packed control record and
/// advances only that lane's route cursor.
#[test]
fn multiplayer_manual_waypoint_cycles_are_lane_local() {
    let (mut sim, _) = two_player_sim(0);
    sim.player_waypoints = vec![
        (1000 * 87_381, 0),
        (2000 * 87_381, 0),
        (3000 * 87_381, 0),
    ];
    let neutral: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    let cycle_once: [u8; 8] = [0, 0, 0, 0, 0, 0x20, 0, 0x80];
    let cycle_twice: [u8; 8] = [0, 0, 0, 0, 0, 0x40, 0, 0x80];
    sim.step_multiplayer(&[cycle_once, cycle_twice]);
    for _ in 1..8 {
        sim.step_multiplayer(&[neutral, neutral]);
    }
    assert_eq!(sim.player_slots[0].active_waypoint, 1);
    assert_eq!(sim.player_slots[1].active_waypoint, 2);
    assert_eq!(sim.active_waypoint, 1, "the workspace exposes local slot 0");
}

/// Capture progression uses the scanning player object's own oracle route
/// cursor. Two clients whose local workspace lanes differ still produce the
/// same multiplayer digest because the digest hashes lane cursors in slot order.
#[test]
fn multiplayer_waypoint_capture_progresses_each_lane_cursor() {
    let (mut sim_a, [sim_a_slot0, sim_a_slot1]) = two_player_sim(0);
    let (mut sim_b, [sim_b_slot0, sim_b_slot1]) = two_player_sim(1);
    for (sim, slot1) in [(&mut sim_a, sim_a_slot1), (&mut sim_b, sim_b_slot1)] {
        sim.player_waypoints = vec![(0, 0), (1000 * 87_381, 0)];
        sim.objects.get_mut(slot1).unwrap().x = 0x2000_0000;
    }
    assert_eq!(sim_a_slot0.index, sim_b_slot0.index);
    assert_eq!(sim_a_slot1.index, sim_b_slot1.index);
    let neutral: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    for tick in 0..8 {
        sim_a.step_multiplayer(&[neutral, neutral]);
        sim_b.step_multiplayer(&[neutral, neutral]);
        assert_eq!(sim_a.digest(), sim_b.digest(), "digest divergence at tick {tick}");
    }
    for sim in [&sim_a, &sim_b] {
        assert_eq!(sim.player_slots[0].active_waypoint, 1, "slot 0 captured A1");
        assert_eq!(sim.player_slots[1].active_waypoint, 0, "slot 1 never captured its active A1");
    }
    assert_eq!(sim_a.active_waypoint, 1, "client A's workspace is slot 0");
    assert_eq!(sim_b.active_waypoint, 0, "client B's workspace is slot 1");
}

/// A solo client on a server lobby still runs the multiplayer path with
/// one lane; the step must behave like ordinary flight.
#[test]
fn multiplayer_single_slot_steps_and_fires() {
    let (mut sim, [slot0_id, _]) = two_player_sim(0);
    // Re-init to a single-slot roster.
    sim.init_player_slots(&[slot0_id], 0);
    assert_eq!(sim.active_player_count, 1);
    let climb_fire_record: [u8; 8] = [0, 0, 0, 0xff, 0x01, 0, 0x80, 0x80];
    for _ in 0..120 {
        sim.step_multiplayer(&[climb_fire_record]);
    }
    let player_object = sim.objects.get(slot0_id).unwrap();
    assert!(player_object.alt > 0xe57fc, "solo multiplayer player did not take off");
    assert!(sim.player_slots[0].weapons.cannon < 500);
}

/// Multiplayer packed records are continuous most ticks: one rotor pulse
/// must latch the actuator through the whole rail traversal, then clear at
/// the parked endpoint so the rail does not immediately reverse. A second
/// pulse after parking runs the rail back down and parks the same way.
#[test]
fn multiplayer_rotor_pulse_parks_at_both_endpoints() {
    let (mut sim, [slot0_id, _]) = two_player_sim(0);
    {
        let object = sim.objects.get_mut(slot0_id).unwrap();
        object.dynamics.rotor_rail = 0;
        object.dynamics.rotor_moving = false;
        object.dynamics.rotor_reversing = false;
    }
    let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    let rotor_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x02, 0x80];
    sim.step_multiplayer(&[rotor_record, neutral_record]);
    for _ in 0..520 {
        sim.step_multiplayer(&[neutral_record, neutral_record]);
    }
    let object = sim.objects.get(slot0_id).unwrap();
    assert_eq!(object.dynamics.rotor_rail, 0x4000_0000, "first pulse did not spool the rotor to full");
    assert!(!object.dynamics.rotor_moving, "full rotor rail did not park");
    assert!(object.dynamics.rotor_reversing, "full endpoint did not arm the downward direction");
    assert_eq!(
        sim.player_slots[0].control_record.unwrap().bytes[6] & 0x02,
        0,
        "parked full rotor keeps re-arming from the persistent input latch"
    );

    sim.step_multiplayer(&[rotor_record, neutral_record]);
    for _ in 0..520 {
        sim.step_multiplayer(&[neutral_record, neutral_record]);
    }
    let object = sim.objects.get(slot0_id).unwrap();
    assert_eq!(object.dynamics.rotor_rail, 0, "second pulse did not spool the rotor back down");
    assert!(!object.dynamics.rotor_moving, "zero rotor rail did not park");
    assert!(!object.dynamics.rotor_reversing, "zero endpoint did not arm the upward direction");
    assert_eq!(
        sim.player_slots[0].control_record.unwrap().bytes[6] & 0x02,
        0,
        "parked zero rotor keeps re-arming from the persistent input latch"
    );
}

/// Artillery acceptance is per-lane state (current target, tracking
/// cache, byte ammunition) driven by the packed record's weapon-class
/// and fire-event nibbles - the same inputs single-player consumes
/// semantically. A lane-0 strike must spawn the invisible area-effect
/// parent exactly like the SP path.
#[test]
fn multiplayer_artillery_dispatch_spawns_area_effect() {
    let (mut sim, _player_ids) = two_player_sim(0);
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x73;
    target_object.x = 2_000_000;
    target_object.z = -3_000_000;
    target_object.alt = 40 * 87_381;
    let target_id = sim.objects.spawn(target_object);
    {
        let player_slot = &mut sim.player_slots[0];
        player_slot.current_target = Some(target_id);
        player_slot.owner_target_tracking.x = 2_000_000;
        player_slot.owner_target_tracking.z = -3_000_000;
        player_slot.owner_target_tracking.y = 40 * 87_381;
        player_slot.owner_target_tracking.valid = 1;
        player_slot.weapons.artillery = 2;
    }
    // byte4 low nibble = one fire event; byte7 = weapon class 4
    // (artillery) | priority-mode level bit, matching the MP test
    // records' 0x80 TM convention.
    let artillery_fire_record: [u8; 8] = [0, 0, 0, 0, 0x01, 0, 0, 0x84];
    let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    sim.step_multiplayer(&[artillery_fire_record, neutral_record]);
    assert!(
        sim.objects
            .iter()
            .any(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER),
        "lane-0 artillery acceptance spawns the invisible area-effect parent"
    );
    assert_eq!(sim.player_slots[0].weapons.artillery, 1, "one round consumed");
    assert_eq!(sim.player_slots[1].weapons.artillery, 0, "remote lane untouched");
}

/// The live host packs artillery fire through
/// `pack_oracle_generation_control` (`weapon_class` = slot index 4,
/// `fire_events` = trigger edge count). Verify the packed bytes the
/// server actually exchanges still decode to an artillery
/// dispatch - a packing regression here is invisible to the raw-record
/// test above.
#[test]
fn multiplayer_artillery_packed_generation_dispatches() {
    let (mut sim, _player_ids) = two_player_sim(0);
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x73;
    target_object.x = 2_000_000;
    target_object.z = -3_000_000;
    target_object.alt = 40 * 87_381;
    let target_id = sim.objects.spawn(target_object);
    {
        let player_slot = &mut sim.player_slots[0];
        player_slot.current_target = Some(target_id);
        player_slot.owner_target_tracking.x = 2_000_000;
        player_slot.owner_target_tracking.z = -3_000_000;
        player_slot.owner_target_tracking.y = 40 * 87_381;
        player_slot.owner_target_tracking.valid = 1;
        player_slot.weapons.artillery = 2;
    }
    let flight_tuning = sim
        .flight
        .as_ref()
        .map(|services| services.tuning)
        .unwrap_or_else(crate::config::FlightTuning::oracle);
    let fire_frame = crate::replay::pack_oracle_generation_control(
        &crate::replay::OracleGenerationInput {
            fire_events: 1,
            trigger_held: true,
            weapon_class: WeaponSlot::Artillery.index() as u8,
            ..Default::default()
        },
        flight_tuning.flight_model,
        &flight_tuning.assists,
        0,
    );
    assert_eq!(fire_frame.bytes[4] & 0x0f, 1, "fire quantum survives packing");
    assert_eq!(fire_frame.bytes[7] & 0x07, 4, "artillery class survives packing");
    let neutral_frame = crate::replay::pack_oracle_generation_control(
        &crate::replay::OracleGenerationInput::default(),
        flight_tuning.flight_model,
        &flight_tuning.assists,
        0,
    );
    sim.step_multiplayer(&[fire_frame.bytes, neutral_frame.bytes]);
    assert!(
        sim.objects
            .iter()
            .any(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER),
        "packed artillery generation spawns the area-effect parent"
    );
    assert_eq!(sim.player_slots[0].weapons.artillery, 1);
}

/// The full barrage: after the 0x1e0-tick initial delay the spawner
/// must emit inbound rounds on its recurrence cadence and each round
/// must land as a damaging blast - the whole chain runs through the
/// shared object phase, so a multiplayer-only break would show up here.
#[test]
fn multiplayer_artillery_barrage_lands_rounds() {
    let (mut sim, _player_ids) = two_player_sim(0);
    let mut target_object = rocket(0, 0);
    target_object.behavior = Behavior::Vehicle;
    target_object.flags = 0x73;
    target_object.x = 2_000_000;
    target_object.z = -3_000_000;
    target_object.alt = 40 * 87_381;
    let target_id = sim.objects.spawn(target_object);
    {
        let player_slot = &mut sim.player_slots[0];
        player_slot.current_target = Some(target_id);
        player_slot.owner_target_tracking.x = 2_000_000;
        player_slot.owner_target_tracking.z = -3_000_000;
        player_slot.owner_target_tracking.y = 40 * 87_381;
        player_slot.owner_target_tracking.valid = 1;
        player_slot.weapons.artillery = 60;
    }
    let flight_tuning = sim
        .flight
        .as_ref()
        .map(|services| services.tuning)
        .unwrap_or_else(crate::config::FlightTuning::oracle);
    let fire_frame = crate::replay::pack_oracle_generation_control(
        &crate::replay::OracleGenerationInput {
            fire_events: 1,
            trigger_held: true,
            weapon_class: WeaponSlot::Artillery.index() as u8,
            ..Default::default()
        },
        flight_tuning.flight_model,
        &flight_tuning.assists,
        0,
    );
    let neutral_frame = crate::replay::pack_oracle_generation_control(
        &crate::replay::OracleGenerationInput {
            trigger_held: true,
            weapon_class: WeaponSlot::Artillery.index() as u8,
            ..Default::default()
        },
        flight_tuning.flight_model,
        &flight_tuning.assists,
        0,
    );
    let mut rounds_seen = 0usize;
    let mut blasts_seen = 0usize;
    // 0x1e0 delay + 0x82 fall + margin: ~800 ticks covers the first
    // several impacts; the full 49-round barrage runs far longer.
    for _ in 0..900 {
        sim.step_multiplayer(&[fire_frame.bytes, neutral_frame.bytes]);
        rounds_seen = rounds_seen.max(
            sim.objects
                .iter()
                .filter(|object| object.rotor == EFFECT_ROLE_ARTILLERY_ROUND)
                .count(),
        );
        blasts_seen = blasts_seen.max(
            sim.objects
                .iter()
                .filter(|object| {
                    object.behavior == Behavior::Effect
                        && object.damage == 1
                        && object.blast_radius != 0
                })
                .count(),
        );
    }
    assert!(rounds_seen > 0, "no inbound artillery round ever spawned");
    assert!(blasts_seen > 0, "no artillery blast ever landed");
}

/// Local lane restore: between ticks `sim.player` and the workspace
/// fields must present the local pilot's post-tick state (HUD path).
#[test]
fn multiplayer_workspace_restores_local_lane() {
    let (mut sim, [slot0_id, slot1_id]) = two_player_sim(1);
    let controls: [[u8; 8]; 2] = [[0, 0, 0, 0, 0, 0, 0, 0x80]; 2];
    sim.step_multiplayer(&controls);
    assert_eq!(sim.player, Some(slot1_id), "local slot 1 stays the workspace player");
    assert_eq!(
        sim.player_slots[0].object,
        Some(slot0_id),
        "slot 0 lane keeps the remote object handle"
    );
}

/// Oracle respawn point selection `00437eac`: the candidate whose
/// minimum distance to every other player lane is largest wins, with
/// ties resolving to the lowest STARTPOS table index.
#[test]
fn mp_respawn_point_select_picks_farthest_from_other_players() {
    let (mut sim, [_slot0_id, _slot1_id]) = two_player_sim(0);
    // slot0 sits at (0,0), slot1 at (0x8000_000,0). Candidates: one near slot1,
    // one far beyond slot1 on the same axis, one off-axis north.
    sim.mp_respawn_points = vec![
        MpRespawnPoint { x: 0x7000_000, z: 0, alt: 0, yaw: 0, pitch: 0, roll: 0 },
        MpRespawnPoint { x: -0x4000_000, z: 0, alt: 0, yaw: 0, pitch: 0, roll: 0 },
        MpRespawnPoint { x: 0x8000_000, z: -0x8000_000, alt: 0, yaw: 0, pitch: 0, roll: 0 },
    ];
    // Slot 0's own position is irrelevant to the scan - only the other
    // lanes' objects bound the candidates. Candidate 1 is ~0xc000_000
    // from slot1; candidate 2 is ~0x8000_000 + minor; candidate 0 sits
    // almost on top of slot1.
    assert_eq!(sim.mp_respawn_point_select(0), Some(1));
    // Slot 1 respawning sees the same table but must skip its own
    // object: candidate 2's diagonal offset from slot 0's origin
    // (0x8000_000 major + half the 0x8000_000 minor) beats candidate
    // 0's pure 0x7000_000 axial distance.
    assert_eq!(sim.mp_respawn_point_select(1), Some(2));
}

/// Two-peer multiplayer stepping: slot 0's helicopter dies, both peers run the
/// respawn primitive at the same boundary, and every subsequent tick
/// stays digest-identical with the airframe back in flight state.
#[test]
fn multiplayer_dead_slot_respawns_digest_identical() {
    let (mut sim_a, [sim_a_slot0, _]) = two_player_sim(0);
    let (mut sim_b, [sim_b_slot0, _]) = two_player_sim(1);
    let respawn_points = vec![
        MpRespawnPoint { x: -0x2000_000, z: 0, alt: 0xe57fc, yaw: 0, pitch: 0, roll: 0 },
        MpRespawnPoint { x: 0x2000_000, z: 0, alt: 0xe57fc, yaw: 0, pitch: 0, roll: 0 },
    ];
    sim_a.mp_respawn_points = respawn_points.clone();
    sim_b.mp_respawn_points = respawn_points;
    // Give both peers the same live-type registration the mission
    // spawn path installs, so hull/type facts restore from the
    // registration exactly like a retail player object.
    for (peer_sim, object_id) in [(&mut sim_a, sim_a_slot0), (&mut sim_b, sim_b_slot0)] {
        let player_object = peer_sim.objects.get(object_id).unwrap().clone();
        peer_sim.register_object_type(object_id, ObjectTypeRegistration {
            type_index: u32::MAX,
            family: MoveFamily::Aircraft,
            flags: player_object.flags,
            hit_points: player_object.hull,
            object_class: 3,
            dead: None,
            upper_extent: 0,
            collision: CollisionProfile::fallback(Behavior::Helicopter),
            body_attachments: Vec::new(),
            turret_attachments: Vec::new(),
            gun_attachments: Vec::new(),
        });
    }
    // Kill slot 0 on both clients and run the death transition. The lane's
    // waypoint cursor is object-indexed oracle state outside the respawn
    // initializer's loadout reset, so it must survive the transition.
    for (peer_sim, object_id) in [(&mut sim_a, sim_a_slot0), (&mut sim_b, sim_b_slot0)] {
        peer_sim.player_slots[0].active_waypoint = 1;
        peer_sim.objects.get_mut(object_id).unwrap().hull = 0;
    }
    let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    sim_a.step_multiplayer(&[neutral_record, neutral_record]);
    sim_b.step_multiplayer(&[neutral_record, neutral_record]);
    assert_eq!(sim_a.mission_state, 0, "multiplayer death does not latch lose");
    assert_eq!(sim_a.digest(), sim_b.digest(), "post-death digests agree");
    let dead_object = sim_a.objects.get(sim_a_slot0).unwrap();
    assert!(dead_object.hull <= 0 || dead_object.flags & OBJECT_DEAD_FLAG != 0 || dead_object.behavior != Behavior::Helicopter,
        "slot 0 entered the death transition before respawn");

    // Both peers select and apply the same respawn at the same boundary.
    assert_eq!(sim_a.mp_respawn_point_select(0), Some(0));
    assert!(sim_a.mp_respawn_player(0));
    assert!(sim_b.mp_respawn_player(0));
    let restored_object = sim_a.objects.get(sim_a_slot0).unwrap();
    assert_eq!(restored_object.behavior, Behavior::Helicopter);
    assert!(restored_object.alive);
    assert!(restored_object.hull > 0, "respawn reloads the live-type hull");
    assert_eq!(restored_object.flags & object_flags::FLAGS_BYTE, 0xb3, "team/priority scanner bits restored");
    assert_eq!((restored_object.x, restored_object.z, restored_object.alt), (-0x2000_000, 0, 0xe57fc));
    assert_eq!(sim_a.mp_respawn_points[0].yaw, restored_object.yaw);
    assert_eq!(sim_a.player_slots[0].active_waypoint, 1, "respawn preserves the object-indexed route cursor");
    assert_eq!(sim_b.player_slots[0].active_waypoint, 1);
    assert_eq!(sim_a.digest(), sim_b.digest(), "respawn digests agree");

    // The re-seated airframe keeps flying under multiplayer stepping.
    for tick in 0..32 {
        sim_a.step_multiplayer(&[neutral_record, neutral_record]);
        sim_b.step_multiplayer(&[neutral_record, neutral_record]);
        assert_eq!(sim_a.digest(), sim_b.digest(), "digest divergence {tick} ticks after respawn");
    }
    let flown_object = sim_a.objects.get(sim_a_slot0).unwrap();
    assert_eq!(flown_object.behavior, Behavior::Helicopter);
    assert!(flown_object.hull > 0);
    assert_eq!(sim_a.player_slots[0].object, Some(sim_a_slot0));
    assert_eq!(sim_b.player_slots[0].object, Some(sim_b_slot0));
}

/// Diagnostic evidence for the thin-client replication contract: a player
/// who stays dead for a long real-play interval (tens of seconds, not the
/// few ticks the digest test covers) must still respawn into an object whose
/// wire projection is a healthy live helicopter. Tracks the wreck slot's
/// alive/flags/lifecycle state across the dead window so retirement or slot
/// reuse hazards are visible rather than theorized.
#[test]
fn multiplayer_long_death_then_respawn_object_state() {
    let (mut sim, [slot0, _]) = two_player_sim(0);
    sim.mp_respawn_points = vec![
        MpRespawnPoint { x: -0x2000_000, z: 0, alt: 0xe57fc, yaw: 0, pitch: 0, roll: 0 },
    ];
    let player_object = sim.objects.get(slot0).unwrap().clone();
    sim.register_object_type(slot0, ObjectTypeRegistration {
        type_index: u32::MAX,
        family: MoveFamily::Aircraft,
        flags: player_object.flags,
        hit_points: player_object.hull,
        object_class: 3,
        dead: None,
        upper_extent: 0,
        collision: CollisionProfile::fallback(Behavior::Helicopter),
        body_attachments: Vec::new(),
        turret_attachments: Vec::new(),
        gun_attachments: Vec::new(),
    });
    sim.objects.get_mut(slot0).unwrap().hull = 0;
    let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];

    let mut retirement_events = 0u32;
    let mut wreck_gone_tick = None;
    for tick in 0..3600u32 {
        sim.step_multiplayer(&[neutral_record, neutral_record]);
        for event in sim.objects.take_lifecycle_events() {
            if !event.allocated && event.index == slot0.index {
                retirement_events += 1;
            }
        }
        if wreck_gone_tick.is_none() {
            let gone = sim
                .objects
                .get_index(slot0.index)
                .map(|object| !object.alive && !object.has_live_flags_byte())
                .unwrap_or(true);
            if gone {
                wreck_gone_tick = Some(tick);
            }
        }
    }
    println!(
        "wreck state after 3600 dead ticks: retirement_events={retirement_events} wreck_gone_tick={wreck_gone_tick:?} object={:?}",
        sim.objects.get_index(slot0.index).map(|object| (object.alive, object.flags, object.behavior))
    );

    assert!(sim.mp_respawn_player(0), "respawn must still apply after a long dead window");
    let restored = sim.objects.get(slot0).unwrap();
    println!(
        "post-respawn object: alive={} flags={:#x} behavior={:?} hull={} type_index={:#x}",
        restored.alive,
        restored.flags,
        restored.behavior,
        restored.hull,
        sim.object_type_index(slot0).unwrap_or(u32::MAX)
    );
    assert_eq!(restored.behavior, Behavior::Helicopter);
    assert!(restored.alive);
    assert!(restored.hull > 0);
    assert_ne!(restored.flags & object_flags::FLAGS_BYTE, 0, "scanner flags byte restored");
}

/// Overtorque stress is lane-local: slot 0 holding maximum collective must
/// not raise slot 1's stress lane. The cockpit torque warning derives from
/// this lane in multiplayer, so cross-lane stress bleed would voice one
/// pilot's warning in every cockpit.
#[test]
fn multiplayer_overtorque_stress_is_lane_local() {
    let (mut sim, [slot0_id, slot1_id]) = two_player_sim(0);
    let neutral: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
    let rotor_on: [u8; 8] = [0, 0, 0, 0, 0, 0, 0x02, 0x80];
    let climb: [u8; 8] = [0, 0, 0, 0xff, 0, 0, 0, 0x80];
    for tick in 0..2400 {
        let slot0_record = if tick == 0 { rotor_on } else { climb };
        sim.step_multiplayer(&[slot0_record, neutral]);
    }
    let stress0 = sim.objects.get(slot0_id).unwrap().dynamics.stress;
    let stress1 = sim.objects.get(slot1_id).unwrap().dynamics.stress;
    assert!(stress0 > 400, "slot 0 never accumulated overtorque stress: {stress0}");
    assert_eq!(stress1, 10, "slot 1 stress moved off its spawn default without any collective input");
}
