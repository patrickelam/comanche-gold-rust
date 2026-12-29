use super::*;

    #[test]
    fn wing_scanner_rescan_hands_old_best_to_second_candidate() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        // The player slot-0 turn now integrates before the WING decision
        // pass, so its post-integration position is live for the expanded
        // object-obstruction scan. Park it far outside the scan window so
        // the rescan handoff under test is not masked by an obstruction hit.
        if let Some(player_id) = sim.player {
            sim.objects.get_mut(player_id).unwrap().x = 0x4000_0000;
        }
        let mut old_target_object = ground_vehicle(15, 0x43);
        old_target_object.x = 100 * 87_381;
        old_target_object.hull = 10_000;
        let old_target_id = sim.objects.spawn(old_target_object);
        let mut second_target_object = ground_vehicle(16, 0x43);
        second_target_object.x = 180 * 87_381;
        second_target_object.hull = 10_000;
        let second_target_id = sim.objects.spawn(second_target_object);
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.alt = 100 * 87_381;
        let wing_id = sim.objects.spawn(wing_object);
        sim.register_wingman_object(wing_id);
        sim.configure_aircraft(wing_id, "wing", 0, 0x31);
        let ai_state_key = object_key(wing_id.index, wing_id.generation);
        let mut aircraft_state = sim.aircraft_ai_state(wing_id).unwrap();
        aircraft_state.target = Some(old_target_id);
        sim.helicopter_ai.insert(ai_state_key, aircraft_state);
        // A 512-tick phase makes ordinary retention fail before the scan,
        // exactly as in the oracle's strict conjunction.
        set_ground_phase(&mut sim, wing_id.index, 512);
        sim.step(&SimInputs::default());
        assert_eq!(sim.aircraft_ai_state(wing_id).unwrap().target, Some(second_target_id));
    }

    #[test]
    fn scanner_equal_weight_tie_inserts_before_occupied_slot() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let observer_object = fixed_wing(8, 0xb3);
        let observer_id = sim.objects.spawn(observer_object);
        let mut first_target_object = ground_vehicle(15, 0x43);
        first_target_object.x = 100 * 87_381;
        first_target_object.hull = 10_000;
        let first_target_id = sim.objects.spawn(first_target_object);
        let mut second_target_object = ground_vehicle(16, 0x43);
        second_target_object.x = -100 * 87_381;
        second_target_object.hull = 10_000;
        let second_target_id = sim.objects.spawn(second_target_object);
        assert!(first_target_id.index < second_target_id.index);
        let observer_snapshot = sim.objects.get(observer_id).unwrap().clone();
        let ranked = sim.scan_threat_candidates(observer_id.index, &observer_snapshot, 0x01, 0, 0);
        assert_eq!(ranked[0], Some(second_target_id), "unsigned byte cascade inserts <= ties before the occupied slot");
        assert_eq!(ranked[1], Some(first_target_id));
    }

    /// Oracle `00450127` enemy-mask derivation at `0045031c..0045032c`:
    /// `mask = (observer_flags & 0xc0) ^ 0xc0`, forced to `0xc0` when the
    /// xor yields zero. A teamless observer (`flags & 0xc0 == 0`) therefore
    /// scans with mask `0xc0` - it engages BOTH team lanes but can never
    /// acquire another teamless object, and teamed observers can never
    /// acquire it either. That asymmetry is oracle behavior, not a bug.
    #[test]
    fn threat_scan_teamless_observer_scans_both_teams_only() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        // Teamless observer: active/collidable/air bits but no 0xc0 lane.
        let observer_object = fixed_wing(8, 0x33);
        let observer_id = sim.objects.spawn(observer_object);
        let mut good_target_object = ground_vehicle(15, 0x83);
        good_target_object.x = 100 * 87_381;
        good_target_object.hull = 10_000;
        let good_target_id = sim.objects.spawn(good_target_object);
        let mut bad_target_object = ground_vehicle(16, 0x43);
        bad_target_object.x = -100 * 87_381;
        bad_target_object.hull = 10_000;
        let bad_target_id = sim.objects.spawn(bad_target_object);
        let mut neutral_target_object = ground_vehicle(17, 0x03);
        neutral_target_object.x = 50 * 87_381;
        neutral_target_object.hull = 10_000;
        let neutral_target_id = sim.objects.spawn(neutral_target_object);
        let observer_snapshot = sim.objects.get(observer_id).unwrap().clone();
        let ranked = sim.scan_threat_candidates(observer_id.index, &observer_snapshot, 0x01, 0, 0);
        assert!(ranked.contains(&Some(good_target_id)), "teamless observer engages the good team: {ranked:?}");
        assert!(ranked.contains(&Some(bad_target_id)), "teamless observer engages the bad team: {ranked:?}");
        assert!(!ranked.contains(&Some(neutral_target_id)), "mask 0xc0 can never select a teamless candidate: {ranked:?}");

        // A good-team observer derives mask 0x40 and likewise rejects the
        // teamless candidate. It shares the origin with the teamless
        // observer; only slot identity separates them.
        let teamed_observer_object = fixed_wing(9, 0xb3);
        let teamed_observer_id = sim.objects.spawn(teamed_observer_object);
        let teamed_observer_snapshot = sim.objects.get(teamed_observer_id).unwrap().clone();
        let ranked = sim.scan_threat_candidates(teamed_observer_id.index, &teamed_observer_snapshot, 0x01, 0, 0);
        assert_eq!(ranked[0], Some(bad_target_id), "good-team observer's 0x40 mask selects the bad team");
        assert!(!ranked.contains(&Some(neutral_target_id)), "teamed scans reject teamless candidates: {ranked:?}");
    }

    /// Oracle `00450127` weight-base divergence at `00450208..0045020c`: for a
    /// front-hemisphere observer (control bit 0x01 clear) the octagonal range
    /// seeded into `ebp` at `004501ed` is overwritten by the forward
    /// projection before the class bonus is added. Two candidates inside the
    /// hemisphere therefore rank by forward distance, not octagonal range:
    /// the closer-in-range candidate at a wider aspect can lose to a
    /// farther-range candidate nearer the nose.
    #[test]
    fn threat_scan_front_hemisphere_weights_by_forward_projection() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        // Observer yaw 0 scans toward negative world z.
        let observer_object = fixed_wing(8, 0xb3);
        let observer_id = sim.objects.spawn(observer_object);
        // Candidate A: 70M ahead and 70M to the side - octagonal range
        // ~91.9M but forward projection ~70M.
        let mut wide_target_object = ground_vehicle(15, 0x63);
        wide_target_object.x = 70_000_000;
        wide_target_object.z = -70_000_000;
        wide_target_object.hull = 10_000;
        let wide_target_id = sim.objects.spawn(wide_target_object);
        // Candidate B: dead ahead at 80M - octagonal range and forward
        // projection both ~80M. Under a range-only weight B wins; under the
        // oracle forward weight A wins.
        let mut ahead_target_object = ground_vehicle(16, 0x63);
        ahead_target_object.x = 0;
        ahead_target_object.z = -80_000_000;
        ahead_target_object.hull = 10_000;
        let ahead_target_id = sim.objects.spawn(ahead_target_object);
        register_target_visibility(&mut sim, wide_target_id, 0x200_000);
        register_target_visibility(&mut sim, ahead_target_id, 0x200_000);
        let observer_snapshot = sim.objects.get(observer_id).unwrap().clone();
        // Control 0x00 = front hemisphere (bit 0x01 clear).
        let ranked = sim.scan_threat_candidates(observer_id.index, &observer_snapshot, 0x00, 0, 0);
        assert_eq!(
            ranked[0],
            Some(wide_target_id),
            "front-hemisphere scan weights by forward projection (70M < 80M): {ranked:?}"
        );
        assert_eq!(ranked[1], Some(ahead_target_id));
    }

    /// An omnidirectional observer (control bit 0x01 set) keeps the octagonal
    /// range as its weight base, so a distant candidate that clears its own
    /// detection radius is retained. This pins the c1m5 wingman case: the
    /// ~150M ground vehicles are visible at the decision pass.
    #[test]
    fn threat_scan_omnidirectional_retains_distant_candidate() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let observer_object = fixed_wing(8, 0xb3);
        let observer_id = sim.objects.spawn(observer_object);
        // ~150M octagonal range on the +z axis - behind the observer's
        // yaw-zero nose, so only an omnidirectional scan can reach it.
        let mut far_target_object = ground_vehicle(15, 0x63);
        far_target_object.x = 0;
        far_target_object.z = 150_000_000;
        far_target_object.hull = 10_000;
        let far_target_id = sim.objects.spawn(far_target_object);
        register_target_visibility(&mut sim, far_target_id, 0x200_000);
        let observer_snapshot = sim.objects.get(observer_id).unwrap().clone();
        let ranked = sim.scan_threat_candidates(observer_id.index, &observer_snapshot, 0x01, 0, 0);
        assert_eq!(
            ranked[0],
            Some(far_target_id),
            "omnidirectional scan retains the distant visible candidate: {ranked:?}"
        );
        // The same geometry under a front-hemisphere scan drops it: the
        // candidate sits behind the observer's nose (forward < 0).
        let ranked = sim.scan_threat_candidates(observer_id.index, &observer_snapshot, 0x00, 0, 0);
        assert!(
            !ranked.contains(&Some(far_target_id)),
            "front-hemisphere scan rejects a behind-plane candidate: {ranked:?}"
        );
    }

    #[test]
    fn ground_threat_scan_retries_on_next_aiming_quantum() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        // Far outside even the priority-boosted detection radius at the
        // initial tick-zero scan, then inside it before tick 16.
        sim.objects.get_mut(player_id).unwrap().z = -5000 * 87_381;
        let tank_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0x03);

        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(tank_id).unwrap().target, None);

        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        for _ in 0..16 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(
            sim.ground_ai_state(tank_id).unwrap().target,
            Some(player_id),
            "a targetless gun rescans on the next 16-tick aiming quantum rather than waiting 256 ticks"
        );
    }

    #[test]
    fn ground_threat_scan_has_no_vertical_tolerance() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        // A high, close good-team target directly ahead. The player scan's
        // quarter-vertical cone would reject this geometry; the oracle's
        // threat-weighted vehicle scanner tests only horizontal range,
        // front hemisphere, and terrain LOS.
        let mut target = ground_vehicle(15, 0xb3);
        target.behavior = Behavior::Structure;
        target.z = -50 * 87_381;
        target.alt = 300 * 87_381;
        let target = sim.objects.spawn(target);
        let tank_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // Control 0x30 keeps bit 0 clear for the front-hemisphere scan but
        // also keeps hold-fire bit 0x08 clear so the target can be retained.
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0x30);
        set_ground_phase(&mut sim, tank_id.index, 16);

        sim.step(&SimInputs::default());
        assert_eq!(
            sim.ground_ai_state(tank_id).unwrap().target,
            Some(target),
            "altitude does not reject a threat-scan candidate"
        );
    }

    #[test]
    fn ground_hold_fire_scan_latches_awareness_without_retaining_target() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let tank_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // Bits 0/1 give the scan/serve their permissive test configuration;
        // bit 3 is the oracle hold-fire/passive bit used by C1M2 POS bytes.
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0x0b);
        set_ground_phase(&mut sim, tank_id.index, 16);

        sim.step(&SimInputs::default());
        assert_eq!(
            sim.ground_ai_state(tank_id).unwrap().target,
            None,
            "hold-fire discards the retained target after the scan"
        );
        assert_eq!(sim.unit_scan_state[21], 1, "SEES latch still writes");
        assert_ne!(
            sim.relational_bits[21] & (1u64 << 15),
            0,
            "ENCO(observer,player-unit) latch still writes"
        );
        assert_eq!(
            sim.music_scan_timers().combat_timer,
            cg_mission::COMBAT_TIMER_RELOAD - 1,
            "the combat-timer write precedes hold-fire rejection and the end-of-tick decrement"
        );

        let key = object_key(tank_id.index, sim.objects.get(tank_id).unwrap().generation);
        sim.ground_ai.get_mut(&key).unwrap().control = 0x03;
        for _ in 0..16 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(
            sim.ground_ai_state(tank_id).unwrap().target,
            Some(player_id),
            "clearing hold-fire lets the next aiming-quantum scan retain the target"
        );
    }

    #[test]
    fn ownship_256_tick_zero_bonus_scan_writes_only_alert_timer() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        let mut target_object = ground_vehicle(21, 0x63);
        // Yaw zero faces toward negative world z in the oracle object scans.
        target_object.z = -100 * 87_381;
        target_object.hull = 10_000;
        let target_id = sim.objects.spawn(target_object);
        register_target_visibility(&mut sim, target_id, 0x200_000);

        // The next object-phase tick is 256, the caseD `DAT_00449b14 & 0xff`
        // alert-scan quantum.
        sim.tick = 255;
        sim.step(&SimInputs::default());

        assert_eq!(
            sim.music_scan_timers().alert_timer,
            cg_mission::ALERT_TIMER_RELOAD - 1,
            "the scan reloads 300 and the frame-end timer phase decrements once"
        );
        assert_eq!(sim.music_scan_timers().combat_timer, 0, "the raw ownship scan is not the AI threat-helper write");
        assert_eq!(sim.current_target, None, "the oracle saves/restores the player's target lane around this scan");
        assert_eq!(sim.unit_scan_state[15], 0, "the alert scan has no SEES/ENCO awareness side effects");
        assert_eq!(sim.player, Some(player_id));
    }

    #[test]
    fn ground_threat_scan_bit_zero_uses_front_hemisphere_not_target_cone() {
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|_, _| -200 * 87_381),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        {
            // 45° left of the tank's nose: outside the player scan's
            // ±26.5° cone, but inside the threat scan hemisphere required
            // when control bit 0x01 is clear.
            let player_object = sim.objects.get_mut(player_id).unwrap();
            player_object.x = 80 * 87_381;
            player_object.z = -80 * 87_381;
        }
        let tank_id = sim.objects.spawn(ground_vehicle(23, 0x63));
        // Control 0x30 has bit zero clear (front hemisphere), slow traverse,
        // and slow fire cadence, but unlike C1M2's initial 0x38 bytes it
        // does not hold fire. The geometry under test is the bit-zero scan
        // aperture rather than the independent hold-fire branch.
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0x30);
        set_ground_phase(&mut sim, tank_id.index, 16);

        sim.step(&SimInputs::default());
        assert_eq!(
            sim.ground_ai_state(tank_id).unwrap().target,
            Some(player_id),
            "front-hemisphere threat scan acquires the good-team player"
        );

        // Control bit 0x10 is set, so the GUN2-family request gate only
        // opens at phase ≡ 0 mod 256; the 32-tick discharge fires then.
        for _ in 0..240 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "turret servo eventually lays within tolerance and fires"
        );
    }

    #[test]
    fn c1m2_t80_lock_uses_exact_signed_boundary_position_delta() {
        let mut sim = Sim::new();
        // A ridge near x=0 lies only on the erroneous non-wrapping long ray.
        // The correct torus-short ray stays near the signed dword boundary.
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(move |x, _| if x > -50_000_000 && x < 50_000_000 { 3_000_000 } else { -100 }),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();

        // X-unit T80 placement bytes from C1M2.POS. Its positive x dword is
        // close to i32::MAX; an approach position at i32::MIN is therefore
        // close on the oracle torus even though the signed mathematical
        // subtraction spans nearly the entire dword range.
        let mut t80_vehicle = ground_vehicle(23, 0x63);
        t80_vehicle.x = 0x781f_fffd;
        t80_vehicle.z = -0x3cc0_0006;
        let t80_id = sim.objects.spawn(t80_vehicle);
        // T80B_H1.3DO type+0xa8 visibility radius, converted by the oracle
        // type binder. T80.AI carries the high-priority bit, so spawn_radius
        // adds the byte-decoded priority bonus to this base.
        register_target_visibility(&mut sim, t80_id, 0x17_3aa2);

        let (dx, dz, bearing) = {
            let player_object = sim.objects.get_mut(player_id).unwrap();
            player_object.x = i64::from(i32::MIN);
            player_object.z = -0x3cc0_0006;
            let dx = wrapped_position_delta(0x781f_fffd - player_object.x);
            let dz = wrapped_position_delta(-0x3cc0_0006 - player_object.z);
            (dx, dz, bearing32(dx, dz))
        };
        assert!(dx.abs() < 0x9a0_0000, "wrapped delta is in detection range: {dx:#x}");
        assert_eq!(dz, 0);
        sim.objects.get_mut(player_id).unwrap().yaw = bearing;

        cycle_once(&mut sim);
        assert_eq!(
            sim.current_target,
            Some(t80_id),
            "C1M2 tank lock follows the short torus LOS/envelope path"
        );
    }

/// Spawn a scan candidate at a signed z displacement. Positive values in
/// these tests mean forward distance; oracle forward at yaw zero is
/// negative world z, so the stored displacement is negated here.
fn target_at(z_displacement: i64, flags: u32) -> Object {
    let mut object = rocket(0, 0);
    object.behavior = Behavior::Vehicle;
    object.flags = flags;
    object.z = -z_displacement;
    object
}

#[test]
fn target_cycle_wraps_through_valid_flagged_objects() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    // Circular object-table ordering is the TM heading scan's ordering;
    // retail starts in priority mode, so select heading scan first.
    select_heading_scan(&mut sim);
    let first_target_id = sim.objects.spawn(target_at(1_000_000, 0x40));
    let mut second_target_object = target_at(2_000_000, 0x80);
    second_target_object.behavior = Behavior::Structure;
    let second_target_id = sim.objects.spawn(second_target_object);
    sim.objects.spawn(target_at(1_500_000, 0));

    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(first_target_id));
    sim.step(&SimInputs { target_break: true, ..SimInputs::default() });
    assert_eq!(sim.current_target, None, "Backspace breaks target lock");
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(first_target_id));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(second_target_id));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(first_target_id), "scan wraps in arena order");
}

#[test]
fn scan_range_gates_at_the_detection_radius_byte_boundary() {
    // Non-priority detection radius is the lower clamp 0x59953ef in
    // object-position units - 93,934,575. Positions are the oracle's
    // own units with no scaling, so the last in-range straight-ahead
    // displacement is 93,934,574 and the first out-of-range is
    // 93,934,575. The scan's z operand is observer.z-target.z, so this
    // forward displacement is the positive/exact pseudoabs direction.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let inside_id = sim.objects.spawn(target_at(93_934_574, 0x40));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(inside_id), "last in-range displacement is cyclable");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.objects.spawn(target_at(93_934_575, 0x40));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "first out-of-range displacement is rejected");
}

#[test]
fn scan_range_extends_for_high_priority_targets() {
    // High-priority targets add 0x1b154e9 to the radius:
    // 0x59953ef + 0x1b154e9 = 122,329,048 object-position units, so a
    // target at 112,000,000 is inside only when it carries the
    // priority bit.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.objects.spawn(target_at(112_000_000, 0x40));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "ordinary target beyond the base clamp is rejected");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let priority_id = sim.objects.spawn(target_at(112_000_000, 0x40 | 0x20));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(priority_id), "priority bonus extends detection range");
}

#[test]
fn scan_radius_uses_registered_oil_pump_type_visibility_boundary() {
    // PUMP.AI's first part is pumpb_h.3do. Its oracle binder derivation
    // is type+0xa8 = 0x1eaccf (2,010,319), giving a scan radius of
    // 0x1eaccf*0x50 + 0x855534 = 0xa1b55e4 (169,563,620) object units.
    const PUMP_TYPE_A8: i64 = 0x1eaccf;
    const PUMP_RADIUS: i64 = 0xa1b55e4;

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let inside_id = sim.objects.spawn(target_at(PUMP_RADIUS - 1, 0x40));
    register_target_visibility(&mut sim, inside_id, PUMP_TYPE_A8);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(inside_id), "last in-range oil-pump displacement is cyclable");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let outside_id = sim.objects.spawn(target_at(PUMP_RADIUS, 0x40));
    register_target_visibility(&mut sim, outside_id, PUMP_TYPE_A8);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "the strict byte boundary rejects the first out-of-range displacement");
}

#[test]
fn scan_radius_uses_registered_oil_tower_upper_clamp_and_exceeds_pump_range() {
    // OILTWR.AI's first part is oiltr_h.3do. Its type+0xa8 is 0xef85b5
    // (15,697,333); the unclamped radius is above the byte-decoded upper
    // clamp, so detection uses exactly 0x125bfb69 (308,018,025). At
    // 200,000,000 units the tower is lockable while the smaller PUMP
    // profile above is not.
    const TOWER_TYPE_A8: i64 = 0xef85b5;
    const TOWER_RADIUS: i64 = DETECTION_RADIUS_MAX;

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let tower = sim.objects.spawn(target_at(200_000_000, 0x40));
    register_target_visibility(&mut sim, tower, TOWER_TYPE_A8);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(tower), "large oil tower remains visible beyond pump range");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let inside_id = sim.objects.spawn(target_at(TOWER_RADIUS - 1, 0x40));
    register_target_visibility(&mut sim, inside_id, TOWER_TYPE_A8);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(inside_id), "last in-range oil-tower displacement is cyclable");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let outside = sim.objects.spawn(target_at(TOWER_RADIUS, 0x40));
    register_target_visibility(&mut sim, outside, TOWER_TYPE_A8);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "upper-clamped radius remains a strict boundary");
}

#[test]
fn detection_radius_is_spawn_snapshot_not_retemplate_collision() {
    const TOWER_TYPE_A8: i64 = 0xef85b5;
    let mut sim = Sim::new();
    let target_id = sim.objects.spawn(target_at(1_000, 0x40 | 0x20));
    register_target_visibility(&mut sim, target_id, TOWER_TYPE_A8);
    let key = object_key(target_id.index, target_id.generation);
    // Later dead-type replacement updates collision geometry and flags,
    // but a non-player oracle DAT_00469580 detection entry is written
    // only at spawn from the original type radius and original priority
    // bit. PLYR/caseD is the explicit dynamic exception tested below.
    sim.destruction.get_mut(&key).unwrap().current_collision.coarse_radius = 0;
    sim.objects.get_mut(target_id).unwrap().flags &= !object_flags::HIGH_PRIORITY_TARGET;
    let object = sim.objects.get(target_id).unwrap().clone();
    assert_eq!(
        sim.detection_radius(target_id.index, &object),
        DETECTION_RADIUS_MAX + DETECTION_RADIUS_PRIORITY_BONUS,
    );
}

#[test]
fn case_d_detection_signature_formula_uses_dynamic_oracle_terms() {
    let object_radius = 0x1eaccfu32;
    let base = case_d_detection_radius(object_radius, 0, 0, 0, false, false, false);
    assert_eq!(
        base,
        object_radius.wrapping_mul(0x40).wrapping_add(0xf7aa_acc0),
        "below the altitude floor the formula is radius*0x40 plus the wrapping negative base"
    );
    let fired = case_d_detection_radius(object_radius, 0, 0, 0, false, true, false);
    assert_eq!(fired.wrapping_sub(base), 0x18f_ff9c, "cannon-fire noise is an additive signature bonus");
    assert_eq!(
        case_d_detection_radius(object_radius, 0, 0, 0, false, true, true),
        0,
        "special-command suppression forces DAT_00469580 to zero"
    );
    let at_floor = case_d_detection_radius(object_radius, 0x21554d, 0, 0, false, false, false);
    let one_above = case_d_detection_radius(object_radius, 0x21554e, 0, 0, false, false, false);
    assert_eq!(at_floor, base);
    assert_eq!(one_above.wrapping_sub(base), 8, "height excess enters at eight units per unit");
    let gear_down = case_d_detection_radius(object_radius, 0, 0, 0x5000_0000, false, false, false);
    assert_eq!(gear_down.wrapping_sub(base), 0x5000_0000 >> 6, "gear rail contributes after the >>6");
}

#[test]
fn wing_detection_signature_formula_uses_aux_rail_without_gear_term() {
    let object_radius = 0x1eaccfu32;
    let base = wing_detection_radius(object_radius, 0, 0, false, false);
    assert_eq!(
        base,
        (object_radius << 6).wrapping_add(0xf7aa_acc0),
        "below the altitude floor the WING tail uses radius<<6 plus the wrapping negative base"
    );
    let at_floor = wing_detection_radius(object_radius, 0x2a_aaa0, 0, false, false);
    let one_above = wing_detection_radius(object_radius, 0x2a_aaa1, 0, false, false);
    assert_eq!(at_floor, base);
    assert_eq!(one_above.wrapping_sub(base), 8, "height excess enters at eight units per unit");
    let open_rail = wing_detection_radius(object_radius, 0, 0x4000_0000, false, false);
    assert_eq!(
        open_rail.wrapping_sub(base),
        (0x4000_0000u32.wrapping_mul(3)) >> 6,
        "DAT_00490d80 is tripled before the shared >>6"
    );
    let efams = wing_detection_radius(object_radius, 0, 0, true, false);
    assert_eq!(efams.wrapping_sub(base), 0xc000_0000 >> 6, "EFAMS uses the fixed WING override");
    let fired = wing_detection_radius(object_radius, 0, 0, false, true);
    assert_eq!(fired.wrapping_sub(base), 0x010a_aa68, "WING cannon noise uses its own additive constant");
}

#[test]
fn player_case_d_detection_radius_rewrites_dynamically_after_cannon_fire() {
    const PLAYER_TYPE_A8: i64 = 0x1eaccf;
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    register_target_visibility(&mut sim, player_id, PLAYER_TYPE_A8);
    {
        let player_object = sim.objects.get_mut(player_id).unwrap();
        player_object.alt = 20 * 87_381;
    }

    sim.tick = 7;
    sim.step(&SimInputs { trigger: true, trigger_events: 1, ..SimInputs::default() });

    assert_eq!(sim.cannon_signature_timer, 4, "accepted cannon fire writes the oracle noise byte");
    let player_object = sim.objects.get(player_id).unwrap().clone();
    let expected = case_d_detection_radius(
        PLAYER_TYPE_A8 as u32,
        player_object.dynamics.agl,
        sim.stores_rail,
        player_object.dynamics.gear_channel as u32,
        sim.efams,
        true,
        false,
    );
    assert_eq!(
        sim.detection_radius(player_id.index, &player_object) as u32,
        expected,
        "the stored scan radius is the dynamic caseD rewrite, not the spawn clamp"
    );
    assert_ne!(
        expected,
        spawn_detection_radius(PLAYER_TYPE_A8 as u32, player_object.flags),
        "test setup must distinguish dynamic rewrite from the spawn-time value"
    );
}

#[test]
fn signature_suppression_command_zeroes_player_detection_radius_for_its_countdown() {
    const PLAYER_TYPE_A8: i64 = 0x1eaccf;
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    register_target_visibility(&mut sim, player_id, PLAYER_TYPE_A8);
    let command = crate::replay::OracleControlFrame::new([0, 0, 0, 0, 0, (5 << 1) | 1, 0, 0]);

    sim.step(&SimInputs { oracle_control: Some(command), ..SimInputs::default() });

    assert_eq!(sim.signature_suppression_countdown, 900);
    let player_object = sim.objects.get(player_id).unwrap().clone();
    assert_eq!(sim.detection_radius(player_id.index, &player_object), 0);
    assert!(sim.unsupported_replay_command.is_none(), "command 5 is implemented caseD state");

    sim.step(&SimInputs::default());
    sim.step(&SimInputs::default());
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.signature_suppression_countdown, 900,
        "DELIBERATE HOST DIVERGENCE: the oracle's four-tick decay is removed; \
         the lane holds its activation value until the host cancels"
    );
}

#[test]
fn signature_suppression_command_applies_through_the_deferred_write_boundary() {
    let command = crate::replay::OracleControlFrame::new([0, 0, 0, 0, 0, (5 << 1) | 1, 0, 0]);
    let mut sim = Sim::new();
    sim.signature_suppression_countdown = 900;
    // Advance to raw tick 3 so the command tick's object-phase tick is 4 -
    // the oracle's DAT_004aa2d0 decay quantum. The decay itself is
    // deliberately absent in this engine; the write boundary the oracle
    // ordering created remains: the packet write lands whole, never
    // partially consumed.
    for _ in 0..3 {
        sim.step(&SimInputs::default());
    }

    sim.step(&SimInputs { oracle_control: Some(command), ..SimInputs::default() });

    assert_eq!(sim.signature_suppression_countdown, 900, "caseD command dispatch writes the full count through the deferred boundary");
    assert!(!sim.signature_suppression_pending);
}

/// Put the sim into the TM heading/circular scan mode exactly as the
/// oracle O key does (`DAT_004acd21 & 0x3f`): retail live play starts
/// with the priority bit set, so circular-scan tests must clear it first.
fn select_heading_scan(sim: &mut Sim) {
    sim.step(&SimInputs { tm_heading: true, ..SimInputs::default() });
}

#[test]
fn scan_rejects_behind_and_off_axis_targets() {
    // Behind the observer: forward must be positive.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    select_heading_scan(&mut sim);
    sim.objects.spawn(target_at(-5_000_000, 0x40));
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "targets behind the nose are not cyclable");

    // Off-axis beyond the ±26.565° cone: lateral*2 > forward. At
    // x=3,000,000 z=-5,000,000 the lateral is 3M against a 5M forward
    // projection - 6 > 5 rejects.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    select_heading_scan(&mut sim);
    let mut off_axis = target_at(5_000_000, 0x40);
    off_axis.x = 3_000_000;
    sim.objects.spawn(off_axis);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "targets outside the 53-degree cone are rejected");

    // Inside the cone: x=1,000,000 z=-5,000,000 - lateral 1M*2=2 <= 5.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    select_heading_scan(&mut sim);
    let mut in_cone = target_at(5_000_000, 0x40);
    in_cone.x = 1_000_000;
    let target_id = sim.objects.spawn(in_cone);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(target_id), "targets inside the cone are cyclable");
}

#[test]
fn scan_vertical_tolerance_is_quarter_forward() {
    // Forward projection at z=5,000,000 is 5M object-position units;
    // the vertical tolerance abs(dy)>>2 <= forward admits up to 20M
    // of altitude difference.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut high = target_at(5_000_000, 0x40);
    high.alt = 25_000_000;
    sim.objects.spawn(high);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "target 25M units above is outside tolerance");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut low_object = target_at(5_000_000, 0x40);
    low_object.alt = 15_000_000;
    let target_id = sim.objects.spawn(low_object);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(target_id), "target 15M units above is inside tolerance");
}

#[test]
fn priority_scan_uses_45_degree_aperture_not_circular_width() {
    // x=3M against forward z=5M is outside the circular scan's doubled
    // lateral test (2*3 > 5), but inside the nearest/priority kernel's
    // undoubled ±45° aperture (3 <= 5).
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut off_axis = target_at(5_000_000, 0x40);
    off_axis.x = 3_000_000;
    let target_id = sim.objects.spawn(off_axis);
    sim.step(&SimInputs { tm_priority: true, ..SimInputs::default() });
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(target_id), "nearest kernel uses the wider oracle aperture");
}

#[test]
fn memory_scan_uses_45_degree_aperture_without_vertical_tolerance() {
    // The same 3M/5M horizontal geometry is outside the circular scan.
    // A 25M altitude difference would also fail the quarter-forward
    // vertical test, but oracle memory scanning has no vertical test.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = target_at(5_000_000, 0x40);
    target.x = 3_000_000;
    target.alt = 25_000_000;
    let target_id = sim.objects.spawn(target);
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert_eq!(sim.target_memory.valid_count, 1, "memory scan memorizes the wide/high target");
    assert_eq!(sim.current_target, Some(target_id));
}

#[test]
fn wide_scan_envelope_admits_side_and_rear_quarter_but_not_rear_cone() {
    let mut sim = Sim::new();
    sim.player_vehicle.target_scan_rear_blind_half_angle =
        Some(cg_mission::oracle_angle_degrees_signed(45));
    spawn_player(&mut sim);

    // Directly abeam at yaw zero: outside every stock scan because the
    // forward projection is zero, but outside the Black Hawk-style 45° rear
    // blind cone.
    let mut side = target_at(0, 0x40);
    side.x = 5_000_000;
    let side_id = sim.objects.spawn(side);
    let priority_diag =
        sim.diagnose_player_scan_candidate(side_id.index, ScanDiagnosticMode::PriorityAny);
    assert!(
        priority_diag.accepted,
        "wide priority scan accepts an abeam target: {priority_diag:?}"
    );
    let memory_diag =
        sim.diagnose_player_scan_candidate(side_id.index, ScanDiagnosticMode::Memory);
    assert!(
        memory_diag.accepted,
        "wide memory scan accepts an abeam target: {memory_diag:?}"
    );
    let circular_diag =
        sim.diagnose_player_scan_candidate(side_id.index, ScanDiagnosticMode::Circular);
    assert_eq!(
        circular_diag.first_rejection,
        Some(ScanRejectReason::HorizontalAperture),
        "the pilot-directed circular heading scan remains deliberately narrow"
    );

    // Rear quarter: behind the nose plane, but farther from the tail than
    // the blind cone boundary. Stock rejects it as behind; wide accepts it.
    let mut rear_quarter = target_at(-2_000_000, 0x40);
    rear_quarter.x = 3_000_000;
    let rear_quarter_id = sim.objects.spawn(rear_quarter);
    let rear_quarter_diag =
        sim.diagnose_player_scan_candidate(rear_quarter_id.index, ScanDiagnosticMode::PriorityAny);
    assert!(
        rear_quarter_diag.accepted,
        "wide scan accepts rear-quarter geometry outside the blind cone: {rear_quarter_diag:?}"
    );

    // Narrowly aft: inside the 45-degree cone directly behind the aircraft.
    let mut rear_cone = target_at(-3_000_000, 0x40);
    rear_cone.x = 2_000_000;
    let rear_cone_id = sim.objects.spawn(rear_cone);
    let rear_cone_diag =
        sim.diagnose_player_scan_candidate(rear_cone_id.index, ScanDiagnosticMode::PriorityAny);
    assert_eq!(rear_cone_diag.first_rejection, Some(ScanRejectReason::BehindObserver));
    assert!(!rear_cone_diag.accepted);
}

#[test]
fn wide_priority_scan_ranks_rear_quarter_by_horizontal_range() {
    let mut sim = Sim::new();
    sim.player_vehicle.target_scan_rear_blind_half_angle =
        Some(cg_mission::oracle_angle_degrees_signed(45));
    spawn_player(&mut sim);
    // Spawn the nearer rear-quarter target first. If its negative forward
    // projection were cast directly into the stock unsigned nearness key,
    // the farther ahead target would overwrite it. Wide-envelope ordering
    // must use horizontal range instead.
    let mut rear_quarter = target_at(-1_000_000, 0x40);
    rear_quarter.x = 3_000_000;
    let rear_quarter_id = sim.objects.spawn(rear_quarter);
    let ahead_id = sim.objects.spawn(target_at(4_000_000, 0x40));
    assert!(ahead_id.index > rear_quarter_id.index);

    sim.step(&SimInputs { tm_priority: true, ..SimInputs::default() });
    cycle_once(&mut sim);

    assert_eq!(
        sim.current_target,
        Some(rear_quarter_id),
        "the nearer rear-quarter target outranks the farther ahead target"
    );
}

#[test]
fn wide_memory_scan_memorizes_rear_quarter_without_vertical_tolerance() {
    let mut sim = Sim::new();
    sim.player_vehicle.target_scan_rear_blind_half_angle =
        Some(cg_mission::oracle_angle_degrees_signed(45));
    spawn_player(&mut sim);
    let mut rear_quarter = target_at(-1_000_000, 0x40);
    rear_quarter.x = 3_000_000;
    rear_quarter.alt = 25_000_000;
    let rear_quarter_id = sim.objects.spawn(rear_quarter);

    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });

    assert_eq!(sim.target_memory.valid_count, 1);
    assert_eq!(sim.current_target, Some(rear_quarter_id));
}

#[test]
fn scanners_have_no_independent_hp_or_alive_prefilter() {
    // Oracle scans rely entirely on classification bits. A not-yet-
    // retemplated object with dead hitpoints or inactive host lifetime
    // state is still scanned when its flags intersect the mask; death
    // exclusion happens because the death path clears bits 0xe0.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = target_at(2_000_000, 0x40);
    target.hull = 0;
    let target_id = sim.objects.spawn(target);
    // The queued scan drains on the (tick+1)&3 boundary after the
    // target's own ticks - keep the host lifetime inactive so the
    // death path does not retemplate the flags first. The scan itself
    // has no alive/hp prefilter.
    sim.objects.get_mut(target_id).unwrap().alive = false;
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(target_id), "classification bits alone gate scan eligibility");
}

#[test]
fn tm_mode_keys_follow_oracle_bit_transitions() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    // P: set priority, clear memory.
    sim.step(&SimInputs { tm_priority: true, ..SimInputs::default() });
    assert!(sim.tm_priority_mode && !sim.tm_memory_mode);
    // Q from (0,1): toggle priority off -> (0,0).
    sim.step(&SimInputs { tm_toggle: true, ..SimInputs::default() });
    assert!(!sim.tm_priority_mode && !sim.tm_memory_mode);
    // Q from (0,0): toggle priority on -> (0,1).
    sim.step(&SimInputs { tm_toggle: true, ..SimInputs::default() });
    assert!(sim.tm_priority_mode && !sim.tm_memory_mode);
    // Tab: set memory -> (1,1); memory wins while both are set.
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert!(sim.tm_memory_mode && sim.tm_priority_mode);
    // Q from (1,1): memory clears, priority survives -> (0,1).
    sim.step(&SimInputs { tm_toggle: true, ..SimInputs::default() });
    assert!(!sim.tm_memory_mode && sim.tm_priority_mode);
    // Tab then Q from (1,0)? Re-enter memory, drop priority first.
    sim.step(&SimInputs { tm_heading: true, ..SimInputs::default() });
    assert!(!sim.tm_memory_mode && !sim.tm_priority_mode, "O clears both bits");
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert!(sim.tm_memory_mode && !sim.tm_priority_mode);
    // Q from (1,0): no toggle, clear memory -> (0,0).
    sim.step(&SimInputs { tm_toggle: true, ..SimInputs::default() });
    assert!(!sim.tm_memory_mode && !sim.tm_priority_mode);
}

#[test]
fn memory_scan_sorts_six_slots_by_priority_weighted_distance() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    // Near non-priority enemy at z=2M: weight 2M + penalty 0xa6aa810.
    // Far priority enemy at z=8M: weight 8M, no penalty. The priority
    // target outranks the nearer ordinary one.
    let near_id = sim.objects.spawn(target_at(2_000_000, 0x40));
    let mut far_object = target_at(8_000_000, 0x40 | 0x20);
    far_object.behavior = Behavior::Structure;
    let far_priority = sim.objects.spawn(far_object);

    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert!(sim.tm_memory_mode);
    assert_eq!(sim.target_memory.valid_count, 2, "two enemies memorized");
    assert_eq!(
        sim.current_target,
        Some(far_priority),
        "weighted sort puts the penalized non-priority target behind the farther priority one"
    );
    // Enter in memory mode cycles memory slots rather than rescanning.
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(near_id), "memory cycle round-robins to the next slot");
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(far_priority), "memory cycle wraps over six slots");
}

#[test]
fn memory_scan_awareness_includes_candidates_displaced_from_the_six_slots() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    // Slot ordering matters: the far non-priority object is encountered
    // first and temporarily inserted. Six later priority objects then
    // push it out of the memory table. Oracle SEES/ENCO writes happen at
    // insertion time, so the displaced object remains relationally seen.
    let mut far_object = target_at(80_000_000, 0x40);
    far_object.unit = Some(cg_mission::UnitRef(20));
    let far_id = sim.objects.spawn(far_object);
    for ordinal in 0..6 {
        let mut near_object = target_at(1_000_000 + ordinal * 100, 0x40 | 0x20);
        near_object.unit = Some(cg_mission::UnitRef(21 + ordinal as u32));
        sim.objects.spawn(near_object);
    }

    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });

    assert_eq!(sim.target_memory.valid_count, 6);
    assert!(
        sim.target_memory.slots.iter().all(|slot| slot.id != Some(far_id)),
        "the far object was displaced by the six later/better candidates"
    );
    assert_eq!(sim.unit_scan_state[15], 1, "the scanning player unit is marked as having seen a target");
    assert_ne!(
        sim.relational_bits[15] & (1u64 << 20),
        0,
        "displaced insertion-time candidates still latch the ENCO relational bit"
    );
}

#[test]
fn scan_diagnosis_classifies_first_oracle_order_rejection() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let out_id = sim.objects.spawn(target_at(93_934_575, 0x40));
    let out_of_range_diag = sim.diagnose_player_scan_candidate(out_id.index, ScanDiagnosticMode::Circular);
    assert_eq!(out_of_range_diag.first_rejection, Some(ScanRejectReason::HorizontalZComponent));
    assert!(!out_of_range_diag.accepted);

    let mut off_axis = target_at(5_000_000, 0x40);
    off_axis.x = 3_000_000;
    let off_axis_id = sim.objects.spawn(off_axis);
    let off_axis_diag = sim.diagnose_player_scan_candidate(off_axis_id.index, ScanDiagnosticMode::Circular);
    assert_eq!(off_axis_diag.first_rejection, Some(ScanRejectReason::HorizontalAperture));

    let inside_id = sim.objects.spawn(target_at(5_000_000, 0x40));
    let inside_diag = sim.diagnose_player_scan_candidate(inside_id.index, ScanDiagnosticMode::Circular);
    assert!(inside_diag.accepted, "in-range in-aperture candidates report no rejection");
    assert_eq!(inside_diag.first_rejection, None);
}

#[test]
fn memory_scan_valid_bytes_and_owner_tracking_follow_oracle_latency() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let target_id = sim.objects.spawn(target_at(2_000_000, 0x40));
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    let active = sim.target_memory.active;
    assert_eq!(sim.current_target, Some(target_id));
    assert_eq!(sim.target_memory.presentation_countdown, 6, "scan resets the presentation countdown");
    assert!(!sim.target_memory.slots[active].valid, "initial scan deliberately does not write the LOS-valid byte");
    assert_eq!(sim.owner_target_tracking.valid, 0, "the one-shot scan/cycle path does not write tracking state");

    // The first every-8 cache refresh copies the memorized position but
    // still copies the not-yet-maintained valid byte as zero.
    while sim.tick < 8 {
        sim.step(&SimInputs::default());
    }
    sim.step(&SimInputs::default());
    assert_eq!(sim.owner_target_tracking.valid, 0);
    assert_eq!(sim.target_tracking_position(), Some((id_coords(&sim, target_id).0, id_coords(&sim, target_id).1, id_coords(&sim, target_id).2)));

    // At the every-16 maintenance instant the countdown decrements first,
    // instantaneous LOS writes the plain slot-valid byte, and the following
    // every-8 refresh copies that byte into the owner lane.
    while sim.tick < 16 {
        sim.step(&SimInputs::default());
    }
    sim.step(&SimInputs::default());
    assert_eq!(sim.target_memory.presentation_countdown, 5);
    assert!(sim.target_memory.slots[active].valid);
    assert_eq!(sim.owner_target_tracking.valid, 1);
}

fn id_coords(sim: &Sim, object_id: ObjectId) -> (i64, i64, i64) {
    let object = sim.objects.get(object_id).unwrap();
    (object.x, object.alt, object.z)
}

#[test]
fn direct_lock_loss_leaves_owner_tracking_byte_and_position_stale() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let target_id = sim.objects.spawn(target_at(2_000_000, 0));
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = 11;
    sim.owner_target_tracking.z = 22;
    sim.owner_target_tracking.y = 33;
    sim.owner_target_tracking.valid = 1;
    // The oracle refresh gate is (mission_tick + 1) & 7 == 0 -
    // the first refresh lands on the tick-7 step.
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.current_target, None, "classification/LOS failure clears the target link");
    assert_eq!(sim.owner_target_tracking.valid, 1, "failure does not clear the latched tracking byte");
    assert_eq!((sim.owner_target_tracking.x, sim.owner_target_tracking.z, sim.owner_target_tracking.y), (11, 22, 33));
}

#[test]
fn memory_mode_break_lock_invalidates_active_slot() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.objects.spawn(target_at(2_000_000, 0x40));
    sim.objects.spawn(target_at(3_000_000, 0x40));
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert_eq!(sim.target_memory.valid_count, 2);
    assert!(sim.current_target.is_some());
    sim.step(&SimInputs { target_break: true, ..SimInputs::default() });
    assert_eq!(sim.current_target, None, "Backspace clears the lock");
    assert_eq!(sim.target_memory.valid_count, 1, "active memory slot is invalidated");
}

#[test]
fn memory_retains_stale_positions_without_decay() {
    // Memory maintenance refreshes positions only while LOS is clear;
    // memorized targets persist until death or flag loss. With no
    // terrain service every LOS probe passes, so positions track live.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let target_id = sim.objects.spawn(target_at(2_000_000, 0x40));
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert_eq!(sim.current_target, Some(target_id));
    // Move the target; after the 16-tick maintenance cadence the
    // memorized position refreshes.
    sim.objects.get_mut(target_id).unwrap().z = 4_000_000;
    for _ in 0..20 {
        sim.step(&SimInputs::default());
    }
    let slot = sim.target_memory.slots[sim.target_memory.active];
    assert_eq!(slot.position.2, 4_000_000, "clear LOS refreshes the memorized position");
    assert!(slot.valid);
    // Kill the target: maintenance drops the slot.
    sim.objects.get_mut(target_id).unwrap().hull = 0;
    for _ in 0..20 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.target_memory.valid_count, 0, "dead targets are dropped from memory");
}

#[test]
fn priority_scan_acquires_nearest_enemy_and_skips_previous() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let near_id = sim.objects.spawn(target_at(3_000_000, 0x40));
    let mut far_target_object = target_at(6_000_000, 0x40);
    far_target_object.behavior = Behavior::Structure;
    let far_id = sim.objects.spawn(far_target_object);
    sim.step(&SimInputs { tm_priority: true, ..SimInputs::default() });
    assert!(sim.tm_priority_mode);

    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(near_id), "pass two acquires the nearest enemy");
    assert_eq!(sim.previous_target, None);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(far_id), "the current target is skip-listed on rescan");
    assert_eq!(sim.previous_target, Some(near_id), "old current becomes previous");
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, None, "with both enemies skip-listed the scan fails");
    assert_eq!(sim.previous_target, None, "total failure clears previous too");
}

#[test]
fn priority_scan_prefers_high_priority_pass() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    // Near ordinary enemy and far high-priority enemy: pass one is
    // restricted to priority targets, so the far one wins despite range.
    sim.objects.spawn(target_at(2_000_000, 0x40));
    let mut far_object = target_at(7_000_000, 0x40 | 0x20);
    far_object.behavior = Behavior::Structure;
    let far_priority = sim.objects.spawn(far_object);
    sim.step(&SimInputs { tm_priority: true, ..SimInputs::default() });
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(far_priority), "pass one is high-priority-only");
}

#[test]
fn memory_scan_ignores_non_enemy_flagged_objects() {
    // The memory scan's 0x40 bit is hard-coded: objects carrying only
    // the 0x80 team bit are never memorized even when scannable.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.objects.spawn(target_at(2_000_000, 0x80));
    sim.step(&SimInputs { tm_hold: true, ..SimInputs::default() });
    assert_eq!(sim.target_memory.valid_count, 0);
    assert_eq!(sim.current_target, None);
}

#[test]
fn direct_lock_refresh_uses_flags_and_los_without_aperture_or_hp_prefilter() {
    // A direct lock is retained by the every-8-tick refresh even when the
    // target is outside the original scan aperture and has dead/inactive
    // host state. The oracle refresh tests only classification bits and
    // terrain LOS; scan geometry owns acquisition, not retention.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = target_at(-2_000_000, 0x40);
    target.hull = 0;
    let target_id = sim.objects.spawn(target);
    // Keep the host lifetime inactive so the dead-hp object does not
    // retemplate its classification bits before the refresh runs.
    sim.objects.get_mut(target_id).unwrap().alive = false;
    sim.current_target = Some(target_id);
    // Reach the first (mission_tick + 1) & 7 == 0 refresh.
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.current_target, Some(target_id), "direct-lock retention has no aperture or hp prefilter");

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let target_id = sim.objects.spawn(target_at(2_000_000, 0));
    sim.current_target = Some(target_id);
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.current_target, None, "clear target-class bits drop the direct lock");
}

#[test]
fn direct_lock_refresh_blocked_los_drops_lock_but_memory_mode_retains_it() {
    fn sim_with_high_terrain() -> Sim {
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|_, _| 3_000_000),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().behavior = Behavior::Vehicle;
        sim
    }

    let mut sim = sim_with_high_terrain();
    let target_id = sim.objects.spawn(target_at(8_000_000, 0x40));
    sim.current_target = Some(target_id);
    // The oracle refresh gate is (mission_tick + 1) & 7 == 0.
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.current_target, None, "blocked terrain LOS drops a direct lock");

    let mut sim = sim_with_high_terrain();
    let target_id = sim.objects.spawn(target_at(8_000_000, 0x40));
    sim.current_target = Some(target_id);
    sim.tm_memory_mode = true;
    sim.target_memory.slots[0].id = Some(target_id);
    sim.target_memory.slots[0].valid = true;
    sim.target_memory.valid_count = 1;
    // Memory maintenance is the every-16 branch - reach tick 15 so
    // both the lock refresh and the maintenance have fired.
    for _ in 0..16 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.current_target, Some(target_id), "TM-HOLD memory mode is exempt from direct-lock loss");
    assert!(!sim.target_memory.slots[0].valid, "the memory slot is stale while LOS remains blocked");
}

#[test]
fn scan_line_of_sight_is_blocked_by_terrain() {
    fn sim_with_terrain(ground: i32) -> Sim {
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(move |_, _| ground),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
        spawn_player(&mut sim);
        // Keep the observer a ground vehicle so this scan test does not
        // exercise the helicopter flight model.
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().behavior = Behavior::Vehicle;
        sim
    }
    // Observer and target both have type+0x9c-raised endpoints (the
    // unregistered vehicle fallback upper extent is 12ft ≈ 1.57M object
    // units). Flat terrain above that raised ray blocks line of sight;
    // low terrain leaves it clear. Even a short ray has one midpoint
    // sample because the oracle always performs one rounded halving.
    let mut blocked = sim_with_terrain(3_000_000);
    blocked.objects.spawn(target_at(8_000_000, 0x40));
    cycle_once(&mut blocked);
    assert_eq!(blocked.current_target, None, "terrain above the ray blocks the scan");

    let mut clear = sim_with_terrain(-100);
    let target_id = clear.objects.spawn(target_at(8_000_000, 0x40));
    cycle_once(&mut clear);
    assert_eq!(clear.current_target, Some(target_id), "terrain below the ray leaves LOS clear");
}

#[test]
fn ground_ai_reverse_player_link_paints_low_slot_player_on_successful_los() {
    // This is the sim-side half of the radar threat-line integration:
    // the ground object's target lane points back at the player, and the
    // same oracle LOS probe used by radar terrain masking refreshes the
    // low-slot target's paint timer to exactly 3.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    let tank_id = sim.objects.spawn(target_at(2_000_000, 0x40));
    sim.configure_ground_vehicle(tank_id, "tank", 0, 0x03);
    let key = object_key(tank_id.index, sim.objects.get(tank_id).unwrap().generation);
    sim.ground_ai.get_mut(&key).unwrap().target = Some(player_id);

    assert_eq!(sim.ground_ai_state(tank_id).and_then(|state| state.target), Some(player_id));
    assert!(sim.terrain_object_line_of_sight_clear(tank_id.index, player_id.index));
    assert_eq!(sim.paint_timer(player_id.index), 3);

    // Spawn/type-reset initialization is the explicit zero writer for the
    // AI-state paint byte; a later successful LOS probe may set it again.
    sim.register_object_type(player_id, test_registration(MoveFamily::GroundVehicle, None));
    assert_eq!(sim.paint_timer(player_id.index), 0);
}

#[test]
fn scan_line_of_sight_uses_short_torus_delta_across_signed_boundary() {
    // C1M2 straddles the signed-dword position boundary: POS x values on
    // opposite sides of ±2^31 can be only a few object units apart on the
    // oracle torus. The LOS ray must use the wrapping short delta. A
    // non-wrapping ray incorrectly travels the long way through x≈0 and
    // is blocked by the ridge encoded below.
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(move |x, _| if x > -50_000_000 && x < 50_000_000 { 3_000_000 } else { -100 }),
        terrain_character: Some(Box::new(|_, _| 0)),
    });
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player_id).unwrap();
        player_object.behavior = Behavior::Vehicle;
        player_object.x = i64::from(i32::MIN) + 1_000_000;
    }
    let mut target = target_at(8_000_000, 0x40 | 0x20);
    target.x = i64::from(i32::MAX) - 1_000_000;
    let target_id = sim.objects.spawn(target);
    cycle_once(&mut sim);
    assert_eq!(sim.current_target, Some(target_id), "wrapped short LOS reaches across the dword boundary");
}

#[test]
fn scan_consumes_at_most_one_scan_per_four_ticks() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let first_target_id = sim.objects.spawn(target_at(1_000_000, 0x40));
    let second_target_id = sim.objects.spawn(target_at(2_000_000, 0x40));
    // Queue two scans; the oracle drain gate is
    // (mission_tick + 1) & 3 == 0, so the first consumption
    // lands on the tick-3 step.
    sim.step(&SimInputs { target_cycle: true, ..SimInputs::default() });
    sim.step(&SimInputs { target_cycle: true, ..SimInputs::default() });
    sim.step(&SimInputs::default());
    sim.step(&SimInputs::default());
    assert_eq!(sim.current_target, Some(first_target_id));
    // The second scan drains on the next (tick+1) & 3 == 0 boundary.
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.current_target, Some(second_target_id), "queued scan drains on the 4-tick cadence");
}
