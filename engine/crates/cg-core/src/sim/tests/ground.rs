use super::*;

    #[test]
    fn ground_waypoint_steering_opposes_bearing_error() {
        let mut sim = Sim::new();
        sim.npc_waypoints.push((b'k', vec![(0, -500 * 87_381)]));
        set_ground_phase(&mut sim, 32, 32);
        let mut vehicle_object = ground_vehicle(20, 0x43);

        for (verb, magnitude) in [
            (GroundMoveVerb::Trck, WHEELED_STEER_CONTROL),
            (GroundMoveVerb::Trac, TRACKED_YAW_RATE_CONTROL),
        ] {
            let mut ai_state = GroundAiState::new(verb, 100, 0);
            // Bearing to the negative-z waypoint is zero. Positive hull yaw
            // therefore gives negative error and the oracle's final NEG
            // stores +K; negative hull yaw gives positive error and -K.
            vehicle_object.yaw = 0x0400_0000;
            sim.update_ground_route_control(32, &vehicle_object, &mut ai_state);
            assert_eq!(ai_state.desired_turn, magnitude, "negative bearing error stores +K");
            if verb.tracked() {
                assert_eq!(ai_state.actual_turn, magnitude);
            }

            ai_state.desired_turn = 0;
            ai_state.actual_turn = 0;
            vehicle_object.yaw = 0u32.wrapping_sub(0x0400_0000);
            sim.update_ground_route_control(32, &vehicle_object, &mut ai_state);
            assert_eq!(ai_state.desired_turn, magnitude.wrapping_neg(), "positive bearing error stores -K");
            if verb.tracked() {
                assert_eq!(ai_state.actual_turn, magnitude.wrapping_neg());
            }
        }
    }

    #[test]
    fn ground_avoidance_uses_signmask_xor_constant() {
        let vehicle_object = ground_vehicle(20, 0x43);
        for (verb, magnitude) in [
            (GroundMoveVerb::Trck, WHEELED_AVOID_STEER_CONTROL),
            (GroundMoveVerb::Trac, TRACKED_AVOID_YAW_RATE),
        ] {
            // Candidate lanes are read live from the object arena: spawn
            // the blocker at slot 1 for both quadrants.
            let mut sim = Sim::new();
            sim.objects.spawn(ground_vehicle(20, 0x43));
            let mut blocker_object = ground_vehicle(0, 0x02);
            // Left-of-nose obstacle: positive bearing error stores exactly +K.
            blocker_object.x = -10 * 87_381;
            blocker_object.z = -20 * 87_381;
            let blocker_id = sim.objects.spawn(blocker_object);
            sim.neighbor_xsort_entries =
                vec![((-10 * 87_381i64) as i32 as u32, blocker_id.index)];
            let mut ai_state = GroundAiState::new(verb, 100, 0);
            sim.apply_ground_obstacle_avoidance(0, &vehicle_object, &mut ai_state);
            assert_eq!(ai_state.desired_turn, magnitude, "positive avoidance error stores +K");

            // Right-of-nose obstacle: negative error stores bitwise-not-K
            // (-K-1), including the oracle's low-bit asymmetry.
            let blocker_object = sim.objects.get_mut_index(blocker_id.index).unwrap();
            blocker_object.x = 10 * 87_381;
            sim.neighbor_xsort_entries =
                vec![((10 * 87_381i64) as i32 as u32, blocker_id.index)];
            let mut ai_state = GroundAiState::new(verb, 100, 0);
            sim.apply_ground_obstacle_avoidance(0, &vehicle_object, &mut ai_state);
            assert_eq!(ai_state.desired_turn, !magnitude, "negative avoidance error stores !K");
        }
    }

    #[test]
    fn ground_route_chain_wraps_final_populated_waypoint_to_group_base() {
        let mut sim = Sim::new();
        // K1..K7 occupy compiled indexes 100..106. Mission compilation links
        // final populated K7 back to K1; intermediate entries use the 0xff
        // sequential-next sentinel.
        sim.npc_waypoints.push((b'k', vec![(0, 0); 7]));
        set_ground_phase(&mut sim, 32, 32);
        let vehicle_object = ground_vehicle(20, 0x43);
        let mut ai_state = GroundAiState::new(GroundMoveVerb::Trck, 106, 0);
        sim.update_ground_route_control(32, &vehicle_object, &mut ai_state);
        assert_eq!(ai_state.route, 100, "K7 explicitly links back to K1");

        ai_state.route = 100;
        sim.update_ground_route_control(32, &vehicle_object, &mut ai_state);
        assert_eq!(ai_state.route, 101, "K1 uses the sequential-next sentinel");
    }

    #[test]
    fn ground_route_cadence_is_object_index_phased() {
        let mut sim = Sim::new();
        sim.npc_waypoints.push((b'k', vec![(0, -500 * 87_381)]));
        sim.tick = 30; // unphased oracle cell is 31
        let vehicle_object = ground_vehicle(20, 0x43);

        let mut unphased_ai_state = GroundAiState::new(GroundMoveVerb::Trck, 100, 0);
        sim.update_ground_route_control(0, &vehicle_object, &mut unphased_ai_state);
        assert_eq!(unphased_ai_state.desired_speed, 0, "index 0 leaves the cell at nonzero phase 31");

        let mut phased_ai_state = GroundAiState::new(GroundMoveVerb::Trck, 100, 0);
        sim.update_ground_route_control(31, &vehicle_object, &mut phased_ai_state);
        assert_ne!(phased_ai_state.desired_speed, 0, "index 31 XORs the cell to zero");
    }

    #[test]
    fn trck_roll_slope_correction_preserves_positive_oracle_defect() {
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            // At yaw zero this lateral slope produces a large negative roll
            // after ground-contact alignment.
            terrain_height: Box::new(|x, _| -x),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
        let mut vehicle_object = ground_vehicle(20, 0x43);
        // The oracle's terrain-alignment block lives inside the routed
        // else-branch; unrouted TRCK skips it entirely.
        let mut ai_state = GroundAiState::new(GroundMoveVerb::Trck, 100, 0);
        set_ground_phase(&mut sim, 0, 16);
        sim.integrate_ground_vehicle(0, &mut vehicle_object, &mut ai_state);
        assert!((vehicle_object.roll as i32) < 0, "test terrain produces negative roll: {:#x}", vehicle_object.roll);
        assert_eq!(
            ai_state.desired_turn,
            WHEELED_SLOPE_STEER_CONTROL,
            "the byte-audited oracle defect stores +K even for negative roll"
        );
    }

    #[test]
    fn ground_fire_cone_uses_previous_desired_before_recompute() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut target_object = ground_vehicle(15, 0xe3);
        target_object.z = -200 * 87_381;
        let target_id = sim.objects.spawn(target_object);
        let tank_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0x03);
        let ai_state_key = object_key(tank_id.index, tank_id.generation);
        {
            let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
            ai_state.target = Some(target_id);
            // Fresh target geometry is straight ahead (desired zero), but
            // the previous quantum's desired yaw is far outside the fire cone.
            ai_state.actual_turret_yaw = 0;
            ai_state.desired_turret_yaw = (TURRET_FIRE_YAW_TOLERANCE * 2) as u32;
        }
        set_ground_phase(&mut sim, tank_id.index, 16);
        sim.step(&SimInputs::default());
        let ai_state = sim.ground_ai_state(tank_id).unwrap();
        assert_eq!(ai_state.fire_request, 0, "stale out-of-cone desired yaw suppresses fire");
        assert_eq!(ai_state.desired_turret_yaw, 0, "desired yaw is recomputed only after the fire test");
    }

    #[test]
    fn ground_direct_fire_sound_selection_matches_constructor_family() {
        assert_eq!(ground_direct_fire_sound(GroundWeapon::Gun1), Some(GUN1_DIRECT_FIRE_SOUND));
        assert_eq!(ground_direct_fire_sound(GroundWeapon::Gun2), Some(GUN2_DIRECT_FIRE_SOUND));
        assert_eq!(ground_direct_fire_sound(GroundWeapon::Gun3), None);
        // GUN4 shares the GUN1-family tracer constructor 004a8ac5 and its
        // 0x0702 sound parameter (ai-vehicles-spec §10-11).
        assert_eq!(ground_direct_fire_sound(GroundWeapon::Gun4), Some(GUN1_DIRECT_FIRE_SOUND));
        assert_eq!(GUN1_DIRECT_FIRE_SOUND, PositionalSoundSpec { sound_number: 7, range_class: 2 });
        assert_eq!(GUN2_DIRECT_FIRE_SOUND, PositionalSoundSpec { sound_number: 10, range_class: 1 });
        assert_eq!(WING_DIRECT_FIRE_SOUND, PositionalSoundSpec { sound_number: 12, range_class: 2 });
    }

    #[test]
    fn ground_tank_scans_good_team_player_and_fires() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        // Yaw zero faces toward negative world z in the oracle object basis.
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let tank_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // TANK = GUN2 helper + TRAC chassis. Control bits 1 and 2 select
        // omnidirectional threat scan and fast turret traverse.
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0x03);
        set_ground_phase(&mut sim, tank_id.index, 16);

        sim.step(&SimInputs::default());

        let ai_state = sim.ground_ai_state(tank_id).expect("tank AI registered");
        assert_eq!(ai_state.target, Some(player_id), "bad-team scanner acquired good-team player");
        assert!(
            !sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "the scan quantum jumps to the servo tail without an immediate shot"
        );

        // The GUN2-family request gate only opens at the phase&0x30==0 aim
        // quantum (phase ≡ 0 mod 64 with bit 0x10 clear); the 32-tick
        // discharge tail then consumes that request in the same tick.
        for _ in 0..48 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "laid turret consumed its fire request and spawned a tracer"
        );
        let direct_fire_events = sim.drain_positional_sound_events();
        assert!(
            !direct_fire_events.is_empty()
                && direct_fire_events.iter().all(|event| event.spec == GUN2_DIRECT_FIRE_SOUND),
            "TANK/WTNK GUN2 fire emits sound 10 class 1 positional one-shots"
        );

        // The discharge begins inside the launcher cylinder. Its owner link
        // must exempt the firing vehicle from the next collision scans -
        // otherwise the shot immediately damages the tank that fired it.
        for _ in 0..4 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(
            sim.objects.get(tank_id).unwrap().hull,
            20,
            "owner-link protection prevents a vehicle tracer from hitting its launcher"
        );

        for _ in 0..40 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.get(player_id).unwrap().hull < 500,
            "vehicle fire-control solution carries the tracer into the player cylinder"
        );
    }

    #[test]
    fn gun4_emplacement_registers_weapon_only_ai_and_fires_tracer() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        // Yaw zero faces toward negative world z in the oracle object basis.
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let zsu_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // GUN4 is the standalone Vulcan emplacement verb: the move table
        // binds it to tick body 0045abe2, a weapon-only span that shares the
        // GUN1 direct-tracer discharge tail but has no chassis stage.
        sim.configure_ground_vehicle(zsu_id, "gun4", 0, 0x03);
        let ai_state = sim.ground_ai_state(zsu_id).expect("gun4 AI registered");
        assert_eq!(ai_state.move_verb, GroundMoveVerb::Gun4);
        let (spawn_x, spawn_z, spawn_alt) = {
            let vehicle_object = sim.objects.get(zsu_id).unwrap();
            (vehicle_object.x, vehicle_object.z, vehicle_object.alt)
        };
        set_ground_phase(&mut sim, zsu_id.index, 16);

        sim.step(&SimInputs::default());
        assert_eq!(
            sim.ground_ai_state(zsu_id).unwrap().target,
            Some(player_id),
            "gun4 threat scan acquired the good-team player"
        );

        // The next aiming quantum lays the centered turret and the
        // GUN1-family every-8-tick discharge tail consumes the request.
        for _ in 0..16 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "GUN4 spawned a tracer bullet"
        );
        let direct_fire_events = sim.drain_positional_sound_events();
        assert!(
            direct_fire_events.iter().any(|event| event.spec == GUN1_DIRECT_FIRE_SOUND),
            "GUN4 uses the GUN1-family 0x0702 positional tracer sound"
        );

        // The standalone GUN4 body has no route controller, avoidance
        // scan, or chassis integrator: the emplacement pose is frozen.
        let vehicle_object = sim.objects.get(zsu_id).unwrap();
        assert_eq!(
            (vehicle_object.x, vehicle_object.z, vehicle_object.alt),
            (spawn_x, spawn_z, spawn_alt),
            "gun4 emplacement never translates"
        );
        assert_eq!(vehicle_object.vx, 0);
        assert_eq!(vehicle_object.vz, 0);
    }

    #[test]
    fn gun1_emplacement_fires_gun1_tracer() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let gun_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // GUN1 tick body 0045a0e4 is the standalone light-gun emplacement:
        // weapon-only, sharing the GUN1-family tracer discharge tail.
        sim.configure_ground_vehicle(gun_id, "gun1", 0, 0x03);
        assert_eq!(
            sim.ground_ai_state(gun_id).unwrap().move_verb,
            GroundMoveVerb::Gun1
        );
        let (spawn_x, spawn_z) = {
            let vehicle_object = sim.objects.get(gun_id).unwrap();
            (vehicle_object.x, vehicle_object.z)
        };
        set_ground_phase(&mut sim, gun_id.index, 16);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(gun_id).unwrap().target, Some(player_id));

        for _ in 0..16 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "GUN1 spawned a tracer bullet"
        );
        assert!(
            sim.drain_positional_sound_events()
                .iter()
                .any(|event| event.spec == GUN1_DIRECT_FIRE_SOUND),
            "GUN1 emits the GUN1-family 0x0702 positional tracer sound"
        );
        let vehicle_object = sim.objects.get(gun_id).unwrap();
        assert_eq!((vehicle_object.x, vehicle_object.z), (spawn_x, spawn_z), "gun1 emplacement never translates");
    }

    #[test]
    fn gun2_emplacement_fires_heavy_direct_fire() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let gun_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // GUN2 tick body 0045a443 is the standalone heavy gun emplacement:
        // weapon-only, using the 004a9e65 direct-fire constructor and the
        // distinct 0x4502d6 scan entry.
        sim.configure_ground_vehicle(gun_id, "gun2", 0, 0x03);
        assert_eq!(
            sim.ground_ai_state(gun_id).unwrap().move_verb,
            GroundMoveVerb::Gun2
        );
        let (spawn_x, spawn_z) = {
            let vehicle_object = sim.objects.get(gun_id).unwrap();
            (vehicle_object.x, vehicle_object.z)
        };
        set_ground_phase(&mut sim, gun_id.index, 16);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(gun_id).unwrap().target, Some(player_id));

        // GUN2's request gate opens only at phase ≡ 0 mod 64 (bit 0x10
        // clear); its 32-tick discharge then fires in the same tick.
        for _ in 0..48 {
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "GUN2 spawned a direct-fire projectile"
        );
        assert!(
            sim.drain_positional_sound_events()
                .iter()
                .any(|event| event.spec == GUN2_DIRECT_FIRE_SOUND),
            "GUN2 emits the 0x0a01 heavy direct-fire positional sound"
        );
        let vehicle_object = sim.objects.get(gun_id).unwrap();
        assert_eq!((vehicle_object.x, vehicle_object.z), (spawn_x, spawn_z), "gun2 emplacement never translates");
    }

    #[test]
    fn gun3_emplacement_uses_missile_cadence_and_fires_rocket() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let launcher_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // GUN3 tick body 0045a842 is the standalone missile emplacement:
        // weapon-only, with the GUN3 request gates and 32-tick consumption.
        // Control bit 0x40 selects the fixed unguided rocket branch.
        sim.configure_ground_vehicle(launcher_id, "gun3", 0, 0x40);
        register_turret_vehicle_type(&mut sim, launcher_id);
        assert_eq!(
            sim.ground_ai_state(launcher_id).unwrap().move_verb,
            GroundMoveVerb::Gun3
        );
        let ai_state_key = object_key(launcher_id.index, launcher_id.generation);
        let target_id = player_id;
        {
            let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
            ai_state.target = Some(target_id);
            ai_state.actual_turret_yaw = 0;
            ai_state.desired_turret_yaw = 0;
        }
        let (spawn_x, spawn_z) = {
            let vehicle_object = sim.objects.get(launcher_id).unwrap();
            (vehicle_object.x, vehicle_object.z)
        };

        // A pending request survives the ordinary 8-tick phase: GUN3
        // consumes only on its object-phased 32-tick quantum.
        sim.ground_ai.get_mut(&ai_state_key).unwrap().fire_request = 1;
        set_ground_phase(&mut sim, launcher_id.index, 8);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(launcher_id).unwrap().fire_request, 1);
        assert!(!sim.objects.iter().any(|object| object.behavior == Behavior::Projectile));

        set_ground_phase(&mut sim, launcher_id.index, 32);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(launcher_id).unwrap().fire_request, 0);
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Projectile),
            "GUN3 consumes the request on the object-phased 32-tick quantum"
        );
        assert!(
            !sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "GUN3 must not emit a direct-fire tracer"
        );
        assert!(
            sim.drain_positional_sound_events().is_empty(),
            "GUN3 must not emit a direct-fire positional one-shot"
        );
        let vehicle_object = sim.objects.get(launcher_id).unwrap();
        assert_eq!((vehicle_object.x, vehicle_object.z), (spawn_x, spawn_z), "gun3 emplacement never translates");
    }

    #[test]
    fn rout_and_setai_effects_drive_compiled_vehicle_route() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let tank_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(tank_id, "tank", 0, 0);
        // K1 is compiled waypoint index 100 in the ten-per-letter grid.
        sim.npc_waypoints.push((b'k', vec![(0, -500 * 87_381)]));
        let trigger_lines: Vec<String> = [
            "if",
            "time, 0",
            "then",
            "route, V, K1",
            "setai, V, 128",
        ].iter().map(|token| token.to_string()).collect();
        let trigger_rules = compile_section(&trigger_lines).expect("route trigger compiles");
        sim.triggers = Some(cg_mission::TriggerRuntime::new(trigger_rules));

        // Trigger evaluation is a 32-tick interpreter quantum and TIME is
        // strict (`ticks < mission_tick`), so a time-zero rule first fires
        // at tick 32. The oracle gates the interpreter on the
        // post-increment mission tick, so the firing step is the one that
        // produces tick 32 - pre-increment `sim.tick` 31.
        sim.tick = 31;
        sim.step(&SimInputs::default());
        let ai_state = sim.ground_ai_state(tank_id).unwrap();
        assert_eq!(ai_state.route, 100, "ROUT writes compiled K1 byte");
        assert_eq!(ai_state.control, 128, "SETA writes control byte verbatim");

        let start_z = sim.objects.get(tank_id).unwrap().z;
        for _ in 0..35 {
            sim.step(&SimInputs::default());
        }
        let vehicle_object = sim.objects.get(tank_id).unwrap();
        assert!(vehicle_object.z < start_z, "tracked chassis drives toward K1: start {start_z:#x}, now {:#x}", vehicle_object.z);
        assert!(vehicle_object.vz < 0, "negative-z route produces physical forward velocity");
    }

    #[test]
    fn c1m2_trck_convoy_route_moves_toward_compiled_k1() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        // First unit-U M35R placement bytes from C1M2.POS. This is the
        // wheeled TRCK chassis, not the tracked TANK/TRAC direct-drive model.
        let mut truck_object = ground_vehicle(20, 0x43);
        truck_object.x = 0x7bfd_fffd;
        truck_object.z = -0x36a0_0006;
        truck_object.yaw = 0xaaaa_aa00;
        let truck_id = sim.objects.spawn(truck_object);
        sim.configure_ground_vehicle(truck_id, "trck", 0, 0);

        // Script K1=(4003,6466), converted exactly like mission load:
        // whole-cell coordinates shifted left by 19 into wrapping object
        // position dwords.
        let object_position_dword = |position: i64| (position as i32) as i64;
        let k1_position = (object_position_dword(4003i64 << 19), object_position_dword(6466i64 << 19));
        sim.npc_waypoints.push((b'k', vec![k1_position]));
        let trigger_lines: Vec<String> = [
            "if",
            "time, 0",
            "then",
            "route, U, K1",
        ].iter().map(|token| token.to_string()).collect();
        sim.triggers = Some(cg_mission::TriggerRuntime::new(
            compile_section(&trigger_lines).expect("route trigger compiles")
        ));

        // Post-increment cadence: the interpreter runs inside the step that
        // produces oracle tick 32.
        sim.tick = 31;
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(truck_id).unwrap().route, 100);
        let range_to_k1 = |sim: &Sim| {
            let vehicle_object = sim.objects.get(truck_id).unwrap();
            oracle_ground_distance(k1_position.0 - vehicle_object.x, k1_position.1 - vehicle_object.z)
        };
        let initial_range = range_to_k1(&sim);
        for _ in 0..900 {
            sim.step(&SimInputs::default());
        }
        let final_range = range_to_k1(&sim);
        assert!(
            final_range < initial_range,
            "wheeled convoy truck closes on K1 across the signed-position map: initial {initial_range:#x}, final {final_range:#x}"
        );
        assert!(
            sim.objects.get(truck_id).unwrap().x != 0x7bfd_fffd
                || sim.objects.get(truck_id).unwrap().z != -0x36a0_0006,
            "TRCK behavior integrates rather than remaining a parked structure"
        );
    }

/// Live LOCO/BOXC body `00438eed`: the consist head integrates the
/// brake/accelerate ramp on `0x46c580 & 0x10`; children copy the parent's
/// stored speed lane at call time, so a child whose parent sits at a
/// higher scan slot sees it one tick stale. The `00439077` jitter draw
/// fires on the object-phased 16-tick cadence once speed reaches 0x38e3.
#[test]
fn loco_consist_brake_release_drives_phased_jitter_draw() {
    // Head loco ahead in +z, one child behind it. Both parked with the
    // brake bit (POS byte 3 = 0x10).
    let mut sim = Sim::new();
    sim.wind.rng = 0x1234_5678;
    // Spawn order decides slots: the child at the lower slot sees its
    // parent's stored lane one tick stale, like oracle scan order.
    let mut car_object = rocket(0, 0);
    car_object.behavior = Behavior::Structure;
    car_object.z = 500_000;
    let car_id = sim.objects.spawn(car_object);
    sim.register_object_type(car_id, test_registration(MoveFamily::Other, None));
    sim.configure_object_move_behavior(car_id, "BOXC", Some(50), None, None);
    sim.objects
        .write_route_control(car_id, 0, 0x10);
    let mut head_object = rocket(0, 0);
    head_object.behavior = Behavior::Structure;
    head_object.z = 1_000_000;
    let head_id = sim.objects.spawn(head_object);
    sim.register_object_type(head_id, test_registration(MoveFamily::Other, None));
    sim.configure_object_move_behavior(head_id, "LOCO", Some(50), None, None);
    sim.objects
        .write_route_control(head_id, 0, 0x10);

    // Parked: the head decays from rest and the child mirrors it - the
    // consist stays put and consumes no RNG draws for sixteen ticks.
    let rng_before = sim.wind.rng;
    for _ in 0..16 {
        sim.step(&SimInputs::default());
    }
    let head_state = sim
        .destruction
        .get(&object_key(head_id.index, head_id.generation))
        .unwrap();
    assert_eq!(head_state.loco_parent, -1, "frontmost z is the consist head");
    assert_eq!(head_state.loco_speed, 0);
    let car_state = sim
        .destruction
        .get(&object_key(car_id.index, car_id.generation))
        .unwrap();
    assert_eq!(
        car_state.loco_parent,
        i64::from(head_id.index),
        "child parents to the z-nearest car ahead"
    );
    assert_eq!(car_state.loco_speed, 0);
    assert_eq!(sim.wind.rng, rng_before, "a parked consist draws nothing");

    // SETA release (0x46c580 write) lets the head accelerate: +0xc8/tick
    // toward the 50<<10 rate cap. Speed crosses 0x38e3 after 73 ticks,
    // and the first object-phased 16-tick cadence after that consumes
    // the jitter draw.
    sim.objects
        .write_route_control(head_id, 0, 0x00);
    for _ in 0..97 {
        sim.step(&SimInputs::default());
    }
    let head_state = sim
        .destruction
        .get(&object_key(head_id.index, head_id.generation))
        .unwrap();
    assert_eq!(
        head_state.loco_speed,
        200 * 97,
        "head integrates the +0xc8 release ramp"
    );
    // The child's slot is lower than the head's, so it reads the
    // previous tick's stored speed - one tick stale like the oracle.
    let car_state = sim
        .destruction
        .get(&object_key(car_id.index, car_id.generation))
        .unwrap();
    assert_eq!(
        car_state.loco_speed,
        200 * 96,
        "child speed is the parent's lane read at call time"
    );
    assert!(
        sim.wind.rng != rng_before,
        "a consist at speed consumes the phased jitter draw"
    );
}

/// LOCO/BOXC `00438f4d..00438fcf`: a consist head with a nonzero route byte
/// captures its compiled waypoint inside radius `0x855534`, writes the
/// `(unit<<8)+route` latch, then advances through the compiler chain byte.
#[test]
fn loco_head_captures_route_waypoint_and_advances_chain() {
    let mut sim = Sim::new();
    // L1/L2 compile to route bytes 110/111. Put the locomotive exactly on
    // L1; the chain advance must leave the universal route lane at L2.
    sim.npc_waypoints.push((b'l', vec![(1000, 2000), (1000, 20_000_000)]));
    let mut head_object = rocket(0, 0);
    head_object.behavior = Behavior::Structure;
    head_object.unit = Some(cg_mission::UnitRef(12)); // M
    head_object.x = 1000;
    head_object.z = 2000;
    let head_id = sim.objects.spawn(head_object);
    sim.register_object_type(head_id, test_registration(MoveFamily::Other, None));
    sim.configure_object_move_behavior(head_id, "LOCO", Some(50), None, None);
    sim.objects.write_route_control(head_id, 110, 0x10);

    sim.step(&SimInputs::default());

    assert!(
        sim.waypoint_latch(cg_mission::UnitRef(12), cg_mission::UnitRef(110)),
        "the train head writes the waypoint latch consumed by WAYP"
    );
    assert_eq!(
        sim.objects.route_control(head_id).map(|(route, _)| route),
        Some(111),
        "L1's sequential chain entry advances the universal route lane to L2"
    );
}

    #[test]
    fn nanu_fires_guided_missile_at_bow_arc_target() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        // Yaw zero faces toward negative world z: a target dead ahead sits
        // inside the NANU ±40° missile arc, so the prefix selects mode 1.
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let ship_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(ship_id, "nanu", 0, 0x03);
        register_turret_vehicle_type(&mut sim, ship_id);
        assert_eq!(
            sim.ground_ai_state(ship_id).unwrap().move_verb,
            GroundMoveVerb::Nanu
        );
        let ai_state_key = object_key(ship_id.index, ship_id.generation);
        {
            let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
            ai_state.target = Some(player_id);
        }
        set_ground_phase(&mut sim, ship_id.index, 32);
        sim.step(&SimInputs::default());
        let ai_state = sim.ground_ai_state(ship_id).unwrap();
        assert_eq!(ai_state.fire_mode, 1, "bow-arc target arms the missile mode");
        assert!(
            sim.objects.iter().any(|object| matches!(
                object.behavior,
                Behavior::Projectile | Behavior::Hellfire | Behavior::Stinger
            )),
            "NANU mode 1 spawns a guided missile through constructor 004a846d"
        );
        assert!(
            !sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "NANU missile mode must not emit a tracer"
        );
    }

    #[test]
    fn nanu_fires_gun_tracer_at_off_bow_target() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        // Beam target at bearing +90°: outside the ±40° missile arc, so the
        // prefix falls to the aimed-turret gun comparison.
        sim.objects.get_mut(player_id).unwrap().x = 200 * 87_381;
        let ship_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(ship_id, "nanu", 0, 0x03);
        register_turret_vehicle_type(&mut sim, ship_id);
        let ai_state_key = object_key(ship_id.index, ship_id.generation);
        let bearing = bearing32(200 * 87_381, 0);
        {
            // Seed the laid-turret state the scan/recompute quanta would
            // have produced: the stale desired yaw is outside the missile
            // arc and the servo error is inside the 4° tolerance.
            let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
            ai_state.target = Some(player_id);
            ai_state.desired_turret_yaw = bearing;
            ai_state.actual_turret_yaw = bearing;
        }
        set_ground_phase(&mut sim, ship_id.index, 32);
        sim.step(&SimInputs::default());
        let ai_state = sim.ground_ai_state(ship_id).unwrap();
        assert_eq!(ai_state.fire_mode, 0, "off-bow target arms the gun mode");
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "NANU mode 0 spawns a GUN1-family tracer"
        );
        assert!(
            sim.drain_positional_sound_events()
                .iter()
                .any(|event| event.spec == GUN1_DIRECT_FIRE_SOUND),
            "NANU gun fire emits the GUN1-family 0x0702 positional tracer sound"
        );
    }

    #[test]
    fn shal_rear_wedge_fires_launcher_tracer() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        // Dead-astern target: the bearing sits in the rear wedge outside
        // the ±160° gun arc, so the SHAL prefix compares against the
        // launcher slew lane and arms mode 1.
        sim.objects.get_mut(player_id).unwrap().z = 200 * 87_381;
        let ship_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(ship_id, "shal", 0, 0x03);
        register_turret_vehicle_type(&mut sim, ship_id);
        let ai_state_key = object_key(ship_id.index, ship_id.generation);
        let bearing = bearing32(0, 200 * 87_381);
        {
            let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
            ai_state.target = Some(player_id);
            ai_state.desired_turret_yaw = bearing;
            ai_state.launcher_slew_yaw = bearing as i32;
        }
        set_ground_phase(&mut sim, ship_id.index, 32);
        sim.step(&SimInputs::default());
        let ai_state = sim.ground_ai_state(ship_id).unwrap();
        assert_eq!(ai_state.fire_mode, 1, "rear-wedge target arms the launcher mode");
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "SHAL mode 1 still discharges a tracer through constructor 004a8ac5"
        );
        assert!(
            !sim.objects.iter().any(|object| matches!(
                object.behavior,
                Behavior::Projectile | Behavior::Hellfire | Behavior::Stinger
            )),
            "SHAL has no guided-missile spawn path"
        );
    }

    #[test]
    fn shal_bow_target_uses_gun_not_launcher() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        sim.objects.get_mut(player_id).unwrap().z = -200 * 87_381;
        let ship_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(ship_id, "shal", 0, 0x03);
        register_turret_vehicle_type(&mut sim, ship_id);
        let ai_state_key = object_key(ship_id.index, ship_id.generation);
        {
            let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
            ai_state.target = Some(player_id);
        }
        set_ground_phase(&mut sim, ship_id.index, 32);
        sim.step(&SimInputs::default());
        assert_eq!(
            sim.ground_ai_state(ship_id).unwrap().fire_mode,
            0,
            "bow target inside the ±160° arc selects the gun comparison"
        );
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
            "SHAL mode 0 fires the bow turret tracer"
        );
    }

    /// LCAC byte audit 0043b0a6 vs 0045e6d0: the landing-craft body is the
    /// shared naval chassis in every route/slope/ramp detail except the
    /// integration shift - logical >>15 instead of >>16 - so a cruising
    /// LCAC covers exactly twice the ground per tick of a NANU at the same
    /// 0x40000000 rail.
    #[test]
    fn lcac_cruises_at_double_the_naval_chassis_rate() {
        let mut displacements = std::collections::HashMap::new();
        for verb in ["nanu", "lcac"] {
            let mut sim = Sim::new();
            sim.flight = Some(flat_flight_services());
            // Route byte 100 = group 'k' index 0; the waypoint sits far
            // dead ahead (yaw zero faces negative z) so the hull never
            // steers or captures inside the window.
            sim.npc_waypoints.push((b'k', vec![(0, -2000 * 87_381)]));
            let ship_id = sim.objects.spawn(ground_vehicle(21, 0x43));
            sim.configure_ground_vehicle(ship_id, verb, 100, 0x03);
            let ai_state_key = object_key(ship_id.index, ship_id.generation);
            {
                // Pin the rail at cruise so the ramp-up transient does not
                // participate: the route quantum only arms the ramp when
                // the lane differs from 0x40000000.
                let ai_state = sim.ground_ai.get_mut(&ai_state_key).unwrap();
                ai_state.desired_speed = 0x4000_0000;
            }
            let start_z = sim.objects.get(ship_id).unwrap().z;
            for _ in 0..200 {
                sim.step(&SimInputs::default());
            }
            let end_z = sim.objects.get(ship_id).unwrap().z;
            displacements.insert(verb, start_z - end_z);
        }
        let nanu = displacements["nanu"];
        let lcac = displacements["lcac"];
        assert!(nanu > 1_000_000, "NANU cruises the window, got {nanu}");
        assert!(
            (lcac - 2 * nanu).abs() <= nanu / 20,
            "LCAC displacement {lcac} is twice NANU {nanu} within 5%"
        );
    }

// ---- Player-driven ground vehicle scan turn (player-ground-vehicles spec).

pub(super) fn test_drive_profile(chassis: crate::vehicle::GroundChassisKind) -> crate::vehicle::GroundVehicleProfile {
    let degrees = cg_mission::oracle_angle_degrees;
    let max_forward_speed = crate::vehicle::ground_speed_mph(30);
    crate::vehicle::GroundVehicleProfile {
        model_asset: "TEST.AI",
        dead_model_asset: "DEADTEST.AI",
        move_verb: match chassis {
            crate::vehicle::GroundChassisKind::Wheeled => "WGUN",
            crate::vehicle::GroundChassisKind::Tracked => "TNK2",
        },
        chassis,
        hull_override: Some(30),
        drive: crate::vehicle::GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: crate::vehicle::ground_speed_mph(10),
            acceleration: (max_forward_speed / 60).max(1),
            brake_deceleration: (max_forward_speed / 20).max(1),
            coast_deceleration: (max_forward_speed / 240).max(1),
            steering_rate: degrees(1) as i32,
            steering_angle_limit: if chassis == crate::vehicle::GroundChassisKind::Wheeled {
                degrees(30) as i32
            } else {
                // Tracked: the limit lane is the maximum yaw rate per tick.
                (degrees(1) / 2) as i32
            },
            pivot_steering: chassis == crate::vehicle::GroundChassisKind::Tracked,
            invert_reverse_steering: true,
        },
        turret: Some(crate::vehicle::GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            pitch_min: -(degrees(10) as i32),
            pitch_max: degrees(20) as i32,
            pitch_min_side: None,
            gun_rest_elevation: 0,
            yaw_trim_rate: degrees(1) as i32,
            pitch_trim_rate: (degrees(1) / 2) as i32,
            lock_on_rate: degrees(2) as i32,
            center_rate: degrees(2) as i32,
        }),
        scan: crate::vehicle::GroundScanProfile::STANDARD,
        weapons: &[crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Cannon,
            discharge: crate::vehicle::GroundDischargeKind::Gun1,
            damage: crate::vehicle::GroundWeaponDamage::TRACER,
            gun_class: None,
            cadence_ticks: 4,
            capacity: 100,
            mounts: &[],
            // The oracle 600 ft/s impulse as a plain literal: this array
            // relies on rvalue static promotion, which a const-fn call
            // would defeat. `muzzle_velocity_fps(600)` evaluates to the
            // same 873810.
            muzzle_velocity: 873_810,
        }],
        collision_damage_scale: crate::vehicle::FIXED_ONE,
        camera_height: 0,
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: 0,
        max_zoom_x100: 173,
        loadout: None,
    }
}

fn spawn_player_ground(
    sim: &mut Sim,
    chassis: crate::vehicle::GroundChassisKind,
) -> (ObjectId, crate::vehicle::GroundVehicleProfile) {
    let profile = test_drive_profile(chassis);
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let id = sim.objects.spawn_player(object);
    sim.player = Some(id);
    sim.configure_ground_vehicle(id, profile.move_verb, 0, 0);
    (id, profile)
}

fn drive_inputs(throttle: i32, steering: i32) -> SimInputs {
    SimInputs {
        ground: crate::vehicle::GroundControlInput {
            throttle,
            steering,
            ..crate::vehicle::GroundControlInput::default()
        },
        ..SimInputs::default()
    }
}

#[test]
fn player_wheeled_drives_forward_and_reverse() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, profile) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);

    // Full throttle forward: yaw zero faces negative world z.
    for _ in 0..240 {
        sim.step(&drive_inputs(1020, 0));
    }
    let object = sim.objects.get(player_id).unwrap();
    assert!(object.z < -1_000_000, "wheeled vehicle advanced forward, z={}", object.z);
    assert_eq!(object.x, 0, "straight throttle produces no lateral drift");
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert_eq!(
        ai_state.actual_speed, profile.drive.max_forward_speed,
        "speed servo reaches the forward rail at sustained full throttle"
    );

    // Reverse: signed throttle backs the vehicle up (true reverse).
    let z_before = object.z;
    for _ in 0..240 {
        sim.step(&drive_inputs(-1020, 0));
    }
    let object = sim.objects.get(player_id).unwrap();
    assert!(object.z > z_before + 500_000, "reverse recovers ground, z={} vs {z_before}", object.z);
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert_eq!(ai_state.actual_speed, -profile.drive.max_reverse_speed);
}

#[test]
fn player_ground_drive_feeds_chassis_motion_loop() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, profile) = spawn_player_ground(
        &mut sim,
        crate::vehicle::GroundChassisKind::Wheeled,
    );

    for _ in 0..240 {
        sim.step(&drive_inputs(1020, 0));
    }
    let sound = sim.object_sound_loop(player_id).unwrap();
    assert_eq!(sound.sound_number, PLAYER_GROUND_VEHICLE_SOUND_NUMBER);
    assert_eq!(sound.range_class, 4);
    assert_eq!(
        sound,
        ground_vehicle_motion_sound_loop(profile.drive.max_forward_speed),
        "full-speed forward binding follows the byte-decoded speed relationship"
    );
    assert!(
        sound.base_pitch > 1 << 16,
        "30 mph pitches the loop above normal speed"
    );

    for _ in 0..240 {
        sim.step(&drive_inputs(-1020, 0));
    }
    assert_eq!(
        sim.object_sound_loop(player_id),
        Some(ground_vehicle_motion_sound_loop(
            -profile.drive.max_reverse_speed,
        )),
        "reverse uses the speed magnitude rather than a nonpositive playback rate"
    );

    for _ in 0..30 {
        sim.step(&SimInputs {
            ground: crate::vehicle::GroundControlInput {
                brake: true,
                ..crate::vehicle::GroundControlInput::default()
            },
            ..SimInputs::default()
        });
    }
    let stopped_sound = sim.object_sound_loop(player_id).unwrap();
    assert_eq!(
        stopped_sound,
        ground_vehicle_motion_sound_loop(0),
        "a stopped vehicle keeps the zero-motion binding the positional scanner rejects"
    );
    assert_eq!(stopped_sound.range_class, 10);
    assert_eq!(stopped_sound.base_pitch, 2);
}

#[test]
fn player_tracked_acceleration_curve_builds_power_with_speed() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, profile) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    let input = drive_inputs(1020, 0);

    sim.step(&input);
    let launch_gain = sim.ground_ai_state(player_id).unwrap().actual_speed;
    assert!(
        launch_gain > profile.drive.acceleration,
        "tracked launch exceeds the flat roster acceleration: gain={launch_gain} base={}",
        profile.drive.acceleration,
    );

    let half_speed = profile.drive.max_forward_speed / 2;
    let key = object_key(player_id.index, player_id.generation);
    sim.ground_ai.get_mut(&key).unwrap().actual_speed = half_speed;
    sim.step(&input);
    let midband_gain = sim.ground_ai_state(player_id).unwrap().actual_speed - half_speed;
    assert!(
        midband_gain > launch_gain * 2,
        "tracked midband acceleration builds well beyond launch: midband={midband_gain} launch={launch_gain}",
    );
}

#[test]
fn player_tracked_drive_uses_shared_comanche_sound_loop() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, profile) = spawn_player_ground(
        &mut sim,
        crate::vehicle::GroundChassisKind::Tracked,
    );

    for _ in 0..240 {
        sim.step(&drive_inputs(1020, 0));
    }

    let sound = sim.object_sound_loop(player_id).unwrap();
    assert_eq!(sound.sound_number, PLAYER_GROUND_VEHICLE_SOUND_NUMBER);
    assert_eq!(
        sound,
        ground_vehicle_motion_sound_loop(profile.drive.max_forward_speed)
    );
}

#[test]
fn ground_vehicle_death_transition_removes_sound_loop() {
    let mut sim = Sim::new();
    let object_id = sim.objects.spawn(ground_vehicle(15, 0x43));
    let mut object = sim.objects.get(object_id).unwrap().clone();
    object.hull = 0;
    let registration = test_registration(MoveFamily::GroundVehicle, None);
    let mut state = DestructionState::new(registration, object.flags, object_id.index);
    let key = object_key(object_id.index, object_id.generation);
    sim.object_sound_loops.insert(
        key,
        ground_vehicle_motion_sound_loop(0x4000),
    );
    let mut events = Vec::new();

    sim.update_destruction_object(object_id.index, &mut object, &mut state, &mut events);

    assert_eq!(
        sim.object_sound_loop(object_id),
        None,
        "the live-to-wreck transition retires the motion loop even though the wreck object remains present"
    );
}

#[test]
fn player_wheeled_brake_stops_and_steering_turns() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    for _ in 0..240 {
        sim.step(&drive_inputs(1020, 0));
    }
    // Held brake bleeds speed far faster than coasting.
    for _ in 0..30 {
        sim.step(&SimInputs {
            ground: crate::vehicle::GroundControlInput {
                brake: true,
                ..crate::vehicle::GroundControlInput::default()
            },
            ..SimInputs::default()
        });
    }
    assert_eq!(
        sim.ground_ai_state(player_id).unwrap().actual_speed,
        0,
        "brake brings the vehicle to a full stop"
    );

    // Steering while moving forward bends the heading away from straight.
    for _ in 0..120 {
        sim.step(&drive_inputs(1020, 1020));
    }
    let object = sim.objects.get(player_id).unwrap();
    assert_ne!(object.yaw, 0, "steering input turns the hull, yaw={:#x}", object.yaw);
    assert_ne!(object.x, 0, "the arc produces lateral displacement");
}

#[test]
fn player_tracked_pivots_in_place() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    let start_x = sim.objects.get(player_id).unwrap().x;
    let start_z = sim.objects.get(player_id).unwrap().z;
    // Zero throttle with steering: the pivot-steering tracked chassis
    // spins without translating.
    for _ in 0..60 {
        sim.step(&drive_inputs(0, 1020));
    }
    let object = sim.objects.get(player_id).unwrap();
    assert_ne!(object.yaw, 0, "tracked pivot steering yaws at zero speed");
    assert_eq!((object.x, object.z), (start_x, start_z), "pivot does not translate");
}

#[test]
fn player_tracked_reverse_inverts_steering_demand() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    // Back up with right steering held: the yaw-rate demand inverts
    // relative to the same input going forward.
    for _ in 0..120 {
        sim.step(&drive_inputs(-1020, 1020));
    }
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert!(ai_state.actual_speed < 0, "vehicle is reversing");
    assert!(
        ai_state.actual_turn < 0,
        "reverse inverts the positive steering input negative, turn={}",
        ai_state.actual_turn
    );
    // Rolling forward again restores the direct mapping.
    for _ in 0..240 {
        sim.step(&drive_inputs(1020, 1020));
    }
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert!(ai_state.actual_speed > 0, "vehicle is rolling forward");
    assert!(ai_state.actual_turn > 0, "forward steering is uninverted");
}

#[test]
fn player_tracked_light_reverse_never_inverts_the_pivot() {
    // Inversion-hysteresis regression: a stationary pivot with the stick
    // a hair off center creeps the hull backward at walking speed, and
    // that creep must not flip the steering sign. Light reverse input
    // (~10% stick, settling near -1mph) never reaches the 2.5mph engage
    // threshold, so the pivot keeps the forward meaning throughout.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    for _ in 0..300 {
        sim.step(&drive_inputs(-100, 1020));
        let ai_state = sim.ground_ai_state(player_id).unwrap();
        assert!(
            ai_state.actual_turn > 0,
            "light reverse creep never inverts the pivot, speed={} turn={}",
            ai_state.actual_speed,
            ai_state.actual_turn
        );
    }
    // Genuine backing still inverts: push the throttle fully back and the
    // demand flips once the vehicle is really moving.
    for _ in 0..120 {
        sim.step(&drive_inputs(-1020, 1020));
    }
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert!(
        ai_state.actual_turn < 0,
        "full reverse still inverts once genuinely backing, turn={}",
        ai_state.actual_turn
    );
    // And the release arrives before the full stop: coasting back down
    // with the stick centered restores the forward meaning at -1mph.
    for _ in 0..600 {
        sim.step(&drive_inputs(0, 1020));
    }
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert!(
        ai_state.actual_turn > 0,
        "the inversion releases on the coast back to a stop, speed={} turn={}",
        ai_state.actual_speed,
        ai_state.actual_turn
    );
}

#[test]
fn player_turret_manual_slew_and_recenter() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    // Manual yaw input slews the absolute turret command.
    for _ in 0..20 {
        sim.step(&SimInputs {
            ground: crate::vehicle::GroundControlInput {
                turret_yaw: 1020,
                ..crate::vehicle::GroundControlInput::default()
            },
            ..SimInputs::default()
        });
    }
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    assert_ne!(ai_state.desired_turret_yaw, 0, "manual input slews the desired turret yaw");
    assert_ne!(ai_state.actual_turret_yaw, 0, "the servo chases the command");
    // Recenter walks the command back toward the hull centerline.
    for _ in 0..200 {
        sim.step(&SimInputs {
            ground: crate::vehicle::GroundControlInput {
                recenter_turret: true,
                ..crate::vehicle::GroundControlInput::default()
            },
            ..SimInputs::default()
        });
    }
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    let residual = ai_state.desired_turret_yaw as i32;
    assert!(
        residual.unsigned_abs() < (cg_mission::oracle_angle_degrees(3)),
        "recenter returns the command near zero, got {residual:#x}"
    );
}

#[test]
fn player_ground_fire_consumes_ammo_and_spawns_discharge() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    sim.weapons.cannon = 10;
    sim.weapon_capacity.cannon = 10;
    sim.selected_weapon = WeaponSlot::Cannon;
    for _ in 0..8 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
    }
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
        "trigger fire spawns the ground discharge projectile"
    );
    assert!(
        sim.weapons.cannon < 10,
        "each accepted shot consumes one round, cannon={}",
        sim.weapons.cannon
    );
    assert!(
        sim.ordnance_owners.values().any(|&owner| owner == player_id.index),
        "the discharge carries the player ownership link"
    );
}

#[test]
fn player_ground_weapon_damage_profile_drives_spawned_payload_metadata() {
    // The roster damage split is both the projectile's visible anti-ground
    // payload lane and the generation-checked metadata consumed when the
    // victim is airborne. This keeps per-weapon lethality independent of
    // the underlying GUN1/GUN2 behavior family.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (_player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    let damage = crate::vehicle::GroundWeaponDamage { ground: 7, air: 1 };
    let crate::vehicle::PlayerPlatform::Ground(mut profile) = sim.player_platform else {
        panic!("ground harness platform")
    };
    let mut weapon = profile.weapons[0];
    weapon.damage = damage;
    profile.weapons = Box::leak(Box::new([weapon]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    sim.weapons.cannon = 10;
    sim.weapon_capacity.cannon = 10;
    sim.selected_weapon = WeaponSlot::Cannon;
    for _ in 0..8 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
    }
    let (bullet_index, bullet) = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Bullet)
        .expect("custom cannon entry spawns a tracer");
    assert_eq!(bullet.hull, 7, "spawned projectile carries the anti-ground payload");
    let key = object_key(bullet_index, bullet.generation);
    assert_eq!(
        sim.ordnance_payloads.get(&key).copied(),
        Some(damage),
        "the live projectile carries the complete air/ground payload split"
    );
}

#[test]
fn player_ground_cannon_release_does_not_drain_banked_quanta_as_a_burst() {
    // Keyboard auto-repeat delivers multiple press events per tick while
    // the trigger is held, banking nibble quanta. The oracle cannon-family
    // split clears ALL banked quanta per accepted shot, so releasing the
    // trigger must stop the stream within one cadence instead of draining
    // the bank as a phantom burst (the 17-round playtest defect).
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (_player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    sim.weapons.cannon = 300;
    sim.weapon_capacity.cannon = 300;
    sim.selected_weapon = WeaponSlot::Cannon;
    // Heavy auto-repeat: three press events per tick for half a second.
    for _ in 0..30 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 3,
            ..SimInputs::default()
        });
    }
    let rounds_at_release = sim.weapons.cannon;
    assert!(
        300 - rounds_at_release < 30,
        "cannon fires at most once per cadence window regardless of banked quanta, consumed={}",
        300 - rounds_at_release,
    );
    // Release: the stream dies immediately, no phantom burst.
    for _ in 0..64 {
        sim.step(&SimInputs::default());
    }
    let drained_after_release = rounds_at_release - sim.weapons.cannon;
    assert!(
        drained_after_release <= 1,
        "at most one in-flight cadence acceptance after release, drained={drained_after_release}",
    );
}

#[test]
fn player_ground_uses_packed_frame_input_when_present() {
    // The multiplayer/replay path: packed oracle bytes decode ahead of the
    // semantic channel, so lockstep peers all consume identical input.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    let mut frame = crate::replay::OracleControlFrame::new([0; 8]);
    frame.set_ground_control_input(crate::vehicle::GroundControlInput {
        throttle: 1016,
        ..crate::vehicle::GroundControlInput::default()
    });
    // Semantic input says reverse; the packed frame must win.
    for _ in 0..240 {
        sim.step(&SimInputs {
            oracle_control: Some(frame),
            ground: crate::vehicle::GroundControlInput {
                throttle: -1020,
                ..crate::vehicle::GroundControlInput::default()
            },
            ..SimInputs::default()
        });
    }
    assert!(
        sim.objects.get(player_id).unwrap().z < -500_000,
        "the packed forward throttle drives the vehicle forward"
    );
}

#[test]
fn player_ground_collision_blocks_and_stops_the_vehicle() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    // Collidable victim vehicle parked ahead on the driving line.
    let mut blocker = ground_vehicle(0, 0x02);
    blocker.z = -3_000_000;
    blocker.hull = 500;
    let blocker_id = sim.objects.spawn(blocker);
    // Drive straight at it far longer than the approach requires.
    for _ in 0..600 {
        sim.step(&drive_inputs(1020, 0));
    }
    let player = sim.objects.get(player_id).unwrap();
    let victim = sim.objects.get(blocker_id).unwrap();
    assert!(
        player.z > victim.z,
        "positional separation never lets the player pass through: player z={} victim z={}",
        player.z,
        victim.z,
    );
    // Continued contact bleeds the speed lane toward zero even at full
    // throttle - the vehicle pushes against the blocker instead of
    // driving through it.
    assert!(
        sim.ground_ai_state(player_id).unwrap().actual_speed.abs() < 200,
        "contact bleeds the speed lane, speed={}",
        sim.ground_ai_state(player_id).unwrap().actual_speed,
    );
}

#[test]
fn player_ground_collision_with_tall_building_never_teleports() {
    // Real mission structures register 3DO collision geometry whose coarse
    // radius is height-inflated far beyond the horizontal cylinder. When
    // the separation math measured penetration against the coarse radii,
    // first horizontal contact read as an instant multi-foot deep overlap
    // and the resolution teleported the vehicle - the collision "bounce"
    // playtesters reported. This test registers exactly that tall-building
    // profile and pins per-tick displacement to driving scale.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    let mut blocker = ground_vehicle(0, 0x02);
    blocker.z = -8_000_000;
    blocker.x = 300_000;
    blocker.hull = 5000;
    blocker.behavior = Behavior::Structure;
    let blocker_id = sim.objects.spawn(blocker);
    let foot = 87_381i64;
    let collision = crate::sim::CollisionProfile {
        // Tall narrow tower: coarse radius is dominated by height while
        // the horizontal cylinder is the actual footprint.
        coarse_radius: 60 * foot,
        horizontal_radius: 10 * foot,
        lower_extent: -2 * foot,
        upper_extent: 50 * foot,
        half_length: 10 * foot,
        half_width: 10 * foot,
    };
    let mut registration = test_registration(MoveFamily::Other, None);
    registration.collision = collision;
    registration.upper_extent = collision.upper_extent;
    sim.register_object_type(blocker_id, registration);
    let mut max_jump = 0i64;
    let mut last = sim.objects.get(player_id).map(|o| (o.x, o.z)).unwrap();
    for _tick in 0..600 {
        sim.step(&drive_inputs(1020, 0));
        let pos = sim.objects.get(player_id).map(|o| (o.x, o.z)).unwrap();
        let jump = (pos.0 - last.0).abs() + (pos.1 - last.1).abs();
        if jump > max_jump {
            max_jump = jump;
        }
        last = pos;
    }
    // The 30mph test profile travels about 64k units per tick; separation
    // adds at most the same-order correction. Anything near a foot-scale
    // multiple of the coarse-radius mismatch (50ft here, ~4.3M units) is
    // the teleport defect.
    assert!(
        max_jump < 250_000,
        "per-tick displacement stays at driving scale through the contact, max={max_jump}",
    );
    let player = sim.objects.get(player_id).unwrap();
    let victim = sim.objects.get(blocker_id).unwrap();
    assert!(
        player.z > victim.z,
        "the player never passes through the building: player z={} victim z={}",
        player.z,
        victim.z,
    );
}

#[test]
fn player_ground_driving_alongside_long_hull_does_not_false_collide() {
    // The oracle cylinder inflates every hull to a circle of its longest
    // half-extent: driving parallel alongside a tank, within a half-length
    // of its flank but clear of its actual width, must not register
    // contact. This is the oriented-rectangle refinement of the player
    // ground collision resolver.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, profile) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    // Give the player realistic narrow box facts instead of the fallback
    // square: the subject enters the test through its narrow half-extent.
    let foot = 87_381i64;
    let mut player_registration = test_registration(MoveFamily::GroundVehicle, None);
    player_registration.collision = crate::sim::CollisionProfile {
        coarse_radius: 10 * foot,
        horizontal_radius: 10 * foot,
        lower_extent: -foot,
        upper_extent: 8 * foot,
        half_length: 10 * foot,
        half_width: 4 * foot,
    };
    sim.register_object_type(player_id, player_registration);
    // Long hull parked on a parallel line, same heading (yaw zero): its
    // half-length reaches well past the player's driving line while its
    // half-width stays clear.
    let mut blocker = ground_vehicle(0, 0x02);
    blocker.z = -3_000_000;
    blocker.x = 1_400_000; // ~16ft lateral separation
    blocker.hull = 5000;
    blocker.behavior = Behavior::Vehicle;
    let blocker_id = sim.objects.spawn(blocker);
    let mut victim_registration = test_registration(MoveFamily::GroundVehicle, None);
    victim_registration.collision = crate::sim::CollisionProfile {
        // T-80 proportions: the circular radius is the gun-forward
        // half-length; the flank is far narrower.
        coarse_radius: 16 * foot,
        horizontal_radius: 16 * foot,
        lower_extent: -foot,
        upper_extent: 8 * foot,
        half_length: 16 * foot,
        half_width: 6 * foot,
    };
    sim.register_object_type(blocker_id, victim_registration);
    // Drive the full length of the victim: box clearance is 16ft - (6+4)ft
    // = 6ft clear, while the circular test would overlap by feet.
    for _ in 0..400 {
        sim.step(&drive_inputs(1020, 0));
    }
    let player = sim.objects.get(player_id).unwrap();
    assert_eq!(
        player.x, 0,
        "no lateral separation displacement while driving clear of the flank, x={}",
        player.x
    );
    assert!(
        player.z < -8_000_000,
        "the drive is uninterrupted past the victim, z={}",
        player.z
    );
    assert_eq!(
        sim.ground_ai_state(player_id).unwrap().actual_speed,
        profile.drive.max_forward_speed,
        "no contact speed bleed on the clear pass"
    );
}

#[test]
fn player_ground_collision_damage_pulse_hits_both_hulls() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Wheeled);
    // Deep overlap on spawn: the victim sits inside the player's coarse
    // radius, so the first scan tick penetrates past half the victim
    // radius and the cadence gate (tick+1)&3==0 decides the pulse.
    let mut blocker = ground_vehicle(0, 0x02);
    blocker.z = -1000;
    blocker.hull = 500;
    let blocker_id = sim.objects.spawn(blocker);
    let player_hull = sim.objects.get(player_id).unwrap().hull;
    // Align the master tick so the first scan is a damage cadence tick.
    sim.tick = 3;
    sim.step(&drive_inputs(0, 0));
    assert!(
        sim.objects.get(player_id).unwrap().hull < player_hull,
        "the deep-contact pulse damages the player hull"
    );
    assert!(
        sim.objects.get(blocker_id).unwrap().hull < 500,
        "the same pulse damages the victim hull"
    );
    // The first separation resolves most of the overlap.
    let player = sim.objects.get(player_id).unwrap();
    let victim = sim.objects.get(blocker_id).unwrap();
    let separation = (player.z - victim.z).abs() + (player.x - victim.x).abs();
    assert!(separation > 500, "positional separation displaces the player out of the victim");
}

#[test]
fn player_ground_turret_follows_the_locked_target() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    // Targetable enemy vehicle straight ahead (oracle forward at yaw zero
    // is negative world z).
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -1_000_000;
    victim.hull = 500;
    let victim_id = sim.objects.spawn(victim);
    register_target_visibility(&mut sim, victim_id, 0x200_000);
    // Acquisition itself is the platform-neutral oracle scan (the
    // helicopter suite covers it); install the lock directly so this test
    // isolates the follow solution.
    sim.current_target = Some(victim_id);
    // Straight ahead: the hull-relative baseline solution sits near zero.
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    let centered = sim.ground_ai_state(player_id).unwrap().desired_turret_yaw as i32;
    assert!(
        centered.unsigned_abs() < cg_mission::oracle_angle_degrees(5),
        "locked target dead ahead centers the desired turret yaw, got {centered:#x}"
    );
    // Yaw the hull right by an eighth-turn. The follow solution must swing
    // the hull-relative desired yaw back the other way so the turret keeps
    // pointing at the target.
    sim.objects.get_mut(player_id).unwrap().yaw = cg_mission::oracle_angle_degrees(45);
    sim.step(&SimInputs::default());
    let swung = sim.ground_ai_state(player_id).unwrap().desired_turret_yaw as i32;
    assert!(
        swung < -(cg_mission::oracle_angle_degrees(30) as i32),
        "hull rotation swings the follow solution opposite, got {swung:#x}"
    );
}

#[test]
fn player_ground_slow_cadence_weapon_fires_immediately_then_spaces() {
    // Cadence is a spacing measure from the last accepted discharge, not
    // an absolute phase window: the first trigger press must fire on the
    // spot even for a 48-tick ATGM cadence, and held fire must not
    // re-open until the spacing elapses.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Stingers,
            discharge: crate::vehicle::GroundDischargeKind::Gun3Guided,
            damage: crate::vehicle::GroundWeaponDamage::GUIDED_MISSILE,
            gun_class: None,
            cadence_ticks: 48,
            capacity: 8,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
    ]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    sim.weapons.stingers = 8;
    sim.weapon_capacity.stingers = 8;
    sim.selected_weapon = WeaponSlot::Stingers;
    // Misalign the master tick so an absolute-phase gate at cadence 48
    // would hold the first shot dozens of ticks out.
    sim.tick = 7;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        ..SimInputs::default()
    });
    assert_eq!(
        sim.weapons.stingers, 7,
        "the first press fires immediately regardless of phase"
    );
    // Held trigger: no second discharge inside the 48-tick spacing.
    for _ in 0..30 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
    }
    assert_eq!(
        sim.weapons.stingers, 7,
        "held fire respects the cadence spacing, stingers={}",
        sim.weapons.stingers
    );
    for _ in 0..30 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
    }
    assert_eq!(
        sim.weapons.stingers, 6,
        "the spacing re-opens after the roster cadence"
    );
}

#[test]
fn player_ground_trigger_presses_during_reload_are_not_queued() {
    // Discrete trigger presses while the cadence is closed must be
    // dropped, not banked: a press inside the reload window that queues
    // up and fires silently when the spacing opens reads as a phantom
    // second shot the driver never asked for.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Stingers,
            discharge: crate::vehicle::GroundDischargeKind::Gun3Guided,
            damage: crate::vehicle::GroundWeaponDamage::GUIDED_MISSILE,
            gun_class: None,
            cadence_ticks: 48,
            capacity: 8,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
    ]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    sim.weapons.stingers = 8;
    sim.weapon_capacity.stingers = 8;
    sim.selected_weapon = WeaponSlot::Stingers;
    // First press: fires immediately.
    sim.step(&SimInputs { trigger: true, trigger_events: 1, ..SimInputs::default() });
    assert_eq!(sim.weapons.stingers, 7);
    // Press and release inside the reload window.
    sim.step(&SimInputs { trigger: true, trigger_events: 1, ..SimInputs::default() });
    sim.step(&SimInputs::default());
    // Well past the cadence with no further input: the reloaded weapon
    // must NOT discharge the queued press.
    for _ in 0..60 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(
        sim.weapons.stingers, 7,
        "a press during reload is dropped, never queued, stingers={}",
        sim.weapons.stingers
    );
}

#[test]
fn player_ground_composite_loadout_fires_cannon_and_guided_missile() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    // Composite table mirroring the BMP-2 roster: autocannon on the Cannon
    // lane plus a GUN3 guided-missile entry on the Stingers lane.
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Cannon,
            discharge: crate::vehicle::GroundDischargeKind::Gun1,
            damage: crate::vehicle::GroundWeaponDamage::TRACER,
            gun_class: None,
            cadence_ticks: 4,
            capacity: 100,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Stingers,
            discharge: crate::vehicle::GroundDischargeKind::Gun3Guided,
            damage: crate::vehicle::GroundWeaponDamage::GUIDED_MISSILE,
            gun_class: None,
            cadence_ticks: 4,
            capacity: 4,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
    ]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    // Targetable victim for the missile lock.
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -1_000_000;
    victim.hull = 500;
    let victim_id = sim.objects.spawn(victim);
    register_target_visibility(&mut sim, victim_id, 0x200_000);
    sim.current_target = Some(victim_id);

    // Cannon lane: trigger fire spawns the direct-fire tracer.
    sim.weapons.cannon = 10;
    sim.weapon_capacity.cannon = 10;
    sim.selected_weapon = WeaponSlot::Cannon;
    for _ in 0..8 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
    }
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
        "the cannon entry fires the GUN1 tracer family"
    );
    assert!(sim.weapons.cannon < 10, "cannon fire consumes cannon rounds");

    // Missile lane: selecting Stingers switches the discharge to the
    // guided-missile branch riding the player target lock.
    sim.weapons.stingers = 2;
    sim.weapon_capacity.stingers = 2;
    sim.selected_weapon = WeaponSlot::Stingers;
    let mut guidance_installed = false;
    for _ in 0..8 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
        // Inspect at the spawn tick itself: the test vehicle has no
        // mount-table registration, so the missile starts at terrain level
        // and can finish its flight within the burst window - a dead
        // missile retires its guidance state into the retired table.
        if sim.objects.iter().any(|object| object.behavior == Behavior::Stinger) {
            guidance_installed =
                !sim.missile_states.is_empty() || !sim.retired_missile_states.is_empty();
            break;
        }
    }
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Stinger),
        "the missile entry fires the GUN3 guided branch"
    );
    assert!(
        sim.weapons.stingers < 2,
        "missile fire consumes the Stingers lane, stingers={}",
        sim.weapons.stingers
    );
    assert!(
        guidance_installed,
        "the guided constructor installs missile guidance state"
    );
}

#[test]
fn player_ground_enhanced_rockets_capture_the_live_lock() {
    // Enhanced-rockets regression: the ground fire path must register the
    // projectile in the rocket-guidance table exactly like the helicopter
    // acceptance lane. Without the registration the round flies ballistic
    // regardless of the enhancement toggle and the player lock.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([crate::vehicle::GroundWeaponProfile {
        slot: WeaponSlot::Rockets,
        discharge: crate::vehicle::GroundDischargeKind::Gun3,
        damage: crate::vehicle::GroundWeaponDamage::ROCKET,
        gun_class: None,
        cadence_ticks: 4,
        capacity: 8,
        mounts: &[],
        muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
    }]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    super::register_turret_vehicle_type(&mut sim, player_id);
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -1_000_000;
    victim.hull = 500;
    let victim_id = sim.objects.spawn(victim);
    register_target_visibility(&mut sim, victim_id, 0x200_000);
    sim.current_target = Some(victim_id);
    sim.enhanced_rockets = true;
    sim.weapons.rockets = 8;
    sim.weapon_capacity.rockets = 8;
    sim.selected_weapon = WeaponSlot::Rockets;

    let mut saw_rocket = false;
    let mut guidance_seen = false;
    for _ in 0..12 {
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
        // Inspect at the spawn tick itself: a dead rocket retires its
        // guidance entry, so the lock capture is only observable while the
        // round lives.
        if sim
            .objects
            .iter()
            .any(|object| object.behavior == Behavior::Projectile)
        {
            saw_rocket = true;
            guidance_seen = sim.rocket_guidance.values().any(|target| *target == victim_id);
            if guidance_seen {
                break;
            }
        }
    }
    assert!(saw_rocket, "the rockets entry fires the unguided GUN3 branch");
    assert!(
        guidance_seen,
        "enhanced rockets capture the firing lane's live lock for ground vehicles"
    );
    assert!(sim.weapons.rockets < 8, "rocket fire consumes the Rockets lane");
}

#[test]
fn player_ground_weapon_cycle_visits_only_table_entries() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Cannon,
            discharge: crate::vehicle::GroundDischargeKind::Gun1,
            damage: crate::vehicle::GroundWeaponDamage::TRACER,
            gun_class: None,
            cadence_ticks: 4,
            capacity: 100,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Stingers,
            discharge: crate::vehicle::GroundDischargeKind::Gun3Guided,
            damage: crate::vehicle::GroundWeaponDamage::GUIDED_MISSILE,
            gun_class: None,
            cadence_ticks: 4,
            capacity: 4,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
    ]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    sim.selected_weapon = WeaponSlot::Cannon;
    // Forward cycle skips Rockets (no table entry) and lands on Stingers.
    sim.step(&SimInputs { weapon_cycle: 1, ..SimInputs::default() });
    assert_eq!(sim.selected_weapon, WeaponSlot::Stingers);
    // Another forward cycle wraps back to Cannon - the only two entries.
    sim.step(&SimInputs { weapon_cycle: 1, ..SimInputs::default() });
    assert_eq!(sim.selected_weapon, WeaponSlot::Cannon);
    // Direct selection of a slot with no table entry is rejected.
    sim.step(&SimInputs { weapon_select: Some(WeaponSlot::Rockets), ..SimInputs::default() });
    assert_eq!(sim.selected_weapon, WeaponSlot::Cannon);
}

#[test]
fn player_ground_locked_cannon_arc_strikes_the_victim() {
    // Ballistic lock-on regression: the aim solution must reference the
    // true muzzle altitude from the mount-transform chain, not the
    // collision profile's upper extent. Referencing the hull top cancels
    // most of the drop compensation at cannon range and the arc falls
    // into the dirt well short of the victim.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    // Realistic mount tables and collision heights on the shooter.
    super::register_turret_vehicle_type(&mut sim, player_id);
    // Victim 600 feet ahead with realistic vertical extents: lower -2ft,
    // upper +6ft, so the aim centre sits 2ft above the origin.
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -i64::from(cg_mission::position_units_for_feet(600));
    victim.hull = 5000;
    let victim_id = sim.objects.spawn(victim);
    let ft = i64::from(cg_mission::position_units_for_feet(1));
    {
        let collision = crate::sim::CollisionProfile {
            coarse_radius: 10 * ft,
            horizontal_radius: 10 * ft,
            lower_extent: -2 * ft,
            upper_extent: 6 * ft,
            half_length: 10 * ft,
            half_width: 5 * ft,
        };
        sim.register_object_type(victim_id, crate::sim::ObjectTypeRegistration {
            type_index: 30,
            family: cg_mission::MoveFamily::GroundVehicle,
            flags: 0x42,
            hit_points: 50,
            object_class: 0,
            dead: None,
            upper_extent: collision.upper_extent,
            collision,
            body_attachments: Vec::new(),
            turret_attachments: Vec::new(),
            gun_attachments: Vec::new(),
        });
    }
    sim.current_target = Some(victim_id);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.weapons.cannon = 500;
    // Converge the turret, then fire one shot and trace the round.
    for _ in 0..200 {
        sim.step(&SimInputs::default());
    }
    sim.step(&SimInputs { trigger: true, trigger_events: 1, ..SimInputs::default() });
    let bullet_id = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == crate::object::Behavior::Bullet)
        .map(|(index, object)| crate::object::ObjectId { index, generation: object.generation })
        .expect("a tracer spawns on the first accepted shot");
    // The arc must carry the round up off the muzzle line: the victim's
    // centre is below the muzzle here, so any apex above the spawn
    // altitude can only come from the ballistic compensation.
    let spawn_alt = sim.objects.get(bullet_id).unwrap().alt;
    let mut apex_alt = spawn_alt;
    for _ in 0..200 {
        sim.step(&SimInputs::default());
        let Some(round) = sim.objects.get(bullet_id) else {
            break;
        };
        apex_alt = apex_alt.max(round.alt);
    }
    assert!(
        apex_alt > spawn_alt,
        "the compensated arc rises above the muzzle line before dropping on the victim"
    );
    let victim_hull = sim.objects.get(victim_id).map(|object| object.hull).unwrap_or(0);
    assert!(
        victim_hull < 5000,
        "the locked cannon arc carries the round into the victim, hull={victim_hull}"
    );
}

#[test]
fn player_ground_locked_rockets_aim_flat_at_the_target() {
    // Rocket lock-on regression: rockets cover the distance under thrust,
    // so the aim solution must not carry the cannon's ballistic lob. On
    // level ground against a same-height victim the barrel should settle
    // within a degree of the geometric line to the target centre.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Cannon,
            discharge: crate::vehicle::GroundDischargeKind::Gun1,
            damage: crate::vehicle::GroundWeaponDamage::TRACER,
            gun_class: None,
            cadence_ticks: 4,
            capacity: 100,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Rockets,
            discharge: crate::vehicle::GroundDischargeKind::Gun3,
            damage: crate::vehicle::GroundWeaponDamage::ROCKET,
        gun_class: None,
            cadence_ticks: 4,
            capacity: 40,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
    ]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    super::register_turret_vehicle_type(&mut sim, player_id);
    // Victim 600 feet ahead at the same altitude, centre 2ft above origin.
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -i64::from(cg_mission::position_units_for_feet(600));
    victim.hull = 5000;
    let victim_id = sim.objects.spawn(victim);
    let ft = i64::from(cg_mission::position_units_for_feet(1));
    {
        let collision = crate::sim::CollisionProfile {
            coarse_radius: 10 * ft,
            horizontal_radius: 10 * ft,
            lower_extent: -2 * ft,
            upper_extent: 6 * ft,
            half_length: 10 * ft,
            half_width: 5 * ft,
        };
        sim.register_object_type(victim_id, crate::sim::ObjectTypeRegistration {
            type_index: 30,
            family: cg_mission::MoveFamily::GroundVehicle,
            flags: 0x42,
            hit_points: 50,
            object_class: 0,
            dead: None,
            upper_extent: collision.upper_extent,
            collision,
            body_attachments: Vec::new(),
            turret_attachments: Vec::new(),
            gun_attachments: Vec::new(),
        });
    }
    sim.current_target = Some(victim_id);
    sim.selected_weapon = WeaponSlot::Rockets;
    sim.weapons.rockets = 40;
    for _ in 0..400 {
        sim.step(&SimInputs::default());
    }
    let state = sim.ground_ai_state(player_id).unwrap();
    let settle_pitch = state.actual_turret_pitch as i32;
    let limit = cg_mission::oracle_angle_degrees(2) as i32;
    eprintln!(
        "settled joint pitch = {settle_pitch:#x} ({:.2} deg), desired = {:#x}",
        settle_pitch as f64 / cg_mission::ANGLE_UNITS_PER_DEGREE as f64,
        state.desired_turret_pitch,
    );
    assert!(
        settle_pitch.unsigned_abs() < limit as u32,
        "rocket lock-on settles within 2 degrees of the direct line, got {settle_pitch:#x}"
    );
}

#[test]
fn player_ground_encode_decode_roundtrip() {
    let input = crate::vehicle::GroundControlInput {
        throttle: 1016,
        steering: -1016,
        turret_yaw: 512,
        turret_pitch: -256,
        brake: true,
        recenter_turret: true,
    };
    let mut frame = crate::replay::OracleControlFrame::new([0; 8]);
    frame.set_ground_control_input(input);
    let decoded = frame.ground_control_input();
    assert_eq!(decoded.throttle, input.throttle - input.throttle % 8);
    assert_eq!(decoded.steering, input.steering);
    assert_eq!(decoded.turret_yaw, input.turret_yaw);
    assert_eq!(decoded.turret_pitch, input.turret_pitch);
    assert!(decoded.brake && decoded.recenter_turret);
    // A special-command frame carries no axes.
    let mut command_frame = crate::replay::OracleControlFrame::new([0xff; 8]);
    command_frame.bytes[5] = 1;
    assert_eq!(
        command_frame.ground_control_input(),
        crate::vehicle::GroundControlInput::default(),
        "command packets decode to neutral ground input"
    );
}

#[test]
fn turret_depression_limit_relaxes_over_the_flanks() {
    let degrees = cg_mission::oracle_angle_degrees;
    // Centerline -5deg, flank -15deg: forward must clamp near the shallow
    // limit, abeam near the deep one, and the pure unit interpolation must
    // be monotone in between.
    let turret = crate::vehicle::GroundTurretProfile {
        yaw_min: None,
        yaw_max: None,
        pitch_min: -(degrees(5) as i32),
        pitch_max: degrees(20) as i32,
        pitch_min_side: Some(-(degrees(15) as i32)),
        gun_rest_elevation: 0,
        yaw_trim_rate: degrees(1) as i32,
        pitch_trim_rate: (degrees(1) / 2) as i32,
        lock_on_rate: degrees(2) as i32,
        center_rate: degrees(2) as i32,
    };
    // CORDIC sine carries sub-unit rounding residue, so exact equality is
    // never required - the rails are pinned within a handful of 2^-32-turn
    // units.
    assert!((turret.effective_pitch_min(0) + degrees(5) as i32).unsigned_abs() < 64);
    assert!((turret.effective_pitch_min(degrees(180) as i32) + degrees(5) as i32).unsigned_abs() < 64);
    let abeam = turret.effective_pitch_min(degrees(90) as i32);
    assert!(
        (abeam - (-(degrees(15) as i32))).unsigned_abs() < degrees(1),
        "abeam depression reaches the flank limit within rounding, got {abeam:#x}"
    );
    let forty_five = turret.effective_pitch_min(degrees(45) as i32);
    assert!(
        forty_five < -(degrees(5) as i32) && forty_five > -(degrees(15) as i32),
        "half-azimuth interpolates strictly between the rails, got {forty_five:#x}"
    );

    // Sim-level pin: manual pitch-down input clamps at the shallow rail
    // while the barrel points forward, then sinks deeper once the turret
    // is slewed abeam.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    let mut turret_profile = profile.turret.unwrap();
    turret_profile.pitch_min = -(degrees(5) as i32);
    turret_profile.pitch_min_side = Some(-(degrees(15) as i32));
    profile.turret = Some(turret_profile);
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    let slew = |turret_yaw: i32, turret_pitch: i32| SimInputs {
        ground: crate::vehicle::GroundControlInput {
            turret_yaw,
            turret_pitch,
            ..crate::vehicle::GroundControlInput::default()
        },
        ..SimInputs::default()
    };
    for _ in 0..400 {
        sim.step(&slew(0, -1020));
    }
    let forward_pitch = sim.ground_ai_state(player_id).unwrap().desired_turret_pitch;
    assert!(
        (forward_pitch + degrees(5) as i32).unsigned_abs() < degrees(1),
        "forward depression clamps at the centerline rail, got {forward_pitch:#x}"
    );
    for _ in 0..1200 {
        sim.step(&slew(1020, -1020));
    }
    let state = sim.ground_ai_state(player_id).unwrap();
    assert!(
        state.desired_turret_pitch < -(degrees(10) as i32),
        "slewed abeam the barrel depresses well past the centerline rail, got {:#x}",
        state.desired_turret_pitch
    );
}

/// Spawn one player ground vehicle whose type registration carries zeroed
/// hull/turret attachments plus the given gun-part attachment table, armed
/// with the given weapon profile. Returns the player id.
fn spawn_muzzled_player(
    sim: &mut Sim,
    gun_attachments: Vec<[i32; 3]>,
    weapons: &'static [crate::vehicle::GroundWeaponProfile],
    pitch_max_degrees: u32,
) -> ObjectId {
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    let mut turret_profile = profile.turret.unwrap();
    turret_profile.pitch_max = cg_mission::oracle_angle_degrees(pitch_max_degrees) as i32;
    profile.turret = Some(turret_profile);
    profile.weapons = weapons;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    object.x = 0;
    object.z = 0;
    object.yaw = 0;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    let collision = crate::sim::CollisionProfile::fallback(Behavior::Vehicle);
    sim.register_object_type(player_id, crate::sim::ObjectTypeRegistration {
        type_index: 40,
        family: cg_mission::MoveFamily::GroundVehicle,
        flags: 0x42,
        hit_points: 50,
        object_class: 0,
        dead: None,
        upper_extent: collision.upper_extent,
        collision,
        body_attachments: vec![[0, 0, 0]],
        turret_attachments: vec![[0, 0, 0]],
        gun_attachments,
    });
    sim.weapons.cannon = 500;
    sim.weapon_capacity.cannon = 500;
    sim.selected_weapon = WeaponSlot::Cannon;
    player_id
}

/// Fire single cannon shots across `steps` ticks, collecting every newly
/// appeared bullet's position keyed by the tick it first showed up.
/// Fire single cannon presses across `steps` ticks, capturing one bullet
/// position per accepted shot (keyed on ammunition consumption, immune to
/// tracer lifespan and arena-slot reuse).
fn collect_bullet_positions(sim: &mut Sim, steps: usize) -> Vec<(i64, i64, i64)> {
    let mut seen: Vec<(i64, i64, i64)> = Vec::new();
    let mut previous_ammo = sim.weapons.cannon;
    for step in 0..steps {
        // Single press, fully released in between: no held-trigger term.
        sim.step(&SimInputs {
            trigger: step % 3 == 0,
            trigger_events: if step % 3 == 0 { 1 } else { 0 },
            ..SimInputs::default()
        });
        if sim.weapons.cannon < previous_ammo {
            previous_ammo = sim.weapons.cannon;
            if let Some(youngest) = sim
                .objects
                .iter()
                .filter(|object| object.behavior == Behavior::Bullet)
                .min_by_key(|object| object.age)
            {
                seen.push((youngest.x, youngest.z, youngest.alt));
            }
        }
    }
    seen
}

#[test]
fn player_ground_muzzle_chains_through_gun_barrel_tip() {
    // The player muzzle continues past the turret pivot through the gun
    // part: with the gun model's attachment 0 ten feet forward of the
    // pivot and a level barrel, the round leaves ten feet ahead of the
    // object origin (yaw zero faces negative world z); elevated vertical,
    // it leaves ten feet ABOVE. This is the barrel-tip chaining the M109
    // and the high-elevation AA mounts need - the oracle NPC chain stops
    // at the pivot and visibly detaches fire from the elevated barrel.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    const LEVEL_WEAPONS: &[crate::vehicle::GroundWeaponProfile] = &[crate::vehicle::GroundWeaponProfile {
        slot: WeaponSlot::Cannon,
        discharge: crate::vehicle::GroundDischargeKind::Gun1,
        damage: crate::vehicle::GroundWeaponDamage::TRACER,
        gun_class: None,
        cadence_ticks: 1,
        capacity: 100,
        mounts: &[],
        muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
    }];
    // Gun attachment 0: 10ft barrel-forward in the 16.16-foot convention.
    let player_id = spawn_muzzled_player(&mut sim, vec![[0, -10 * 65536, 0]], LEVEL_WEAPONS, 12);
    let first = collect_bullet_positions(&mut sim, 3);
    assert_eq!(first.len(), 1, "one press fires one round");
    let (_, dz, _) = first[0];
    // The spawn is ten feet forward of the origin modulo at most one tick
    // of integration travel inside the construction step.
    assert!(
        dz <= -9 * 87_381 && dz >= -21 * 87_381,
        "level barrel: the round spawns about ten feet forward of the pivot, dz={dz}"
    );

    // Elevate the barrel fully vertical and fire again: the muzzle climbs
    // to ten feet above the pivot and the forward reach collapses.
    let slew_up = SimInputs {
        ground: crate::vehicle::GroundControlInput {
            turret_pitch: 1020,
            ..crate::vehicle::GroundControlInput::default()
        },
        ..SimInputs::default()
    };
    // Re-profile for the vertical reach, then slew until the servo
    // converges at the rail.
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    let mut turret_profile = profile.turret.unwrap();
    turret_profile.pitch_max = cg_mission::oracle_angle_degrees(90) as i32;
    profile.turret = Some(turret_profile);
    profile.weapons = LEVEL_WEAPONS;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    for _ in 0..600 {
        sim.step(&slew_up);
    }
    let elevated = sim.ground_ai_state(player_id).unwrap().actual_turret_pitch;
    assert!(
        elevated > cg_mission::oracle_angle_degrees(80) as i32,
        "the servo converged near vertical, got {elevated:#x}"
    );
    let mut vertical_shot = None;
    let previous_ammo = sim.weapons.cannon;
    for step in 0..6 {
        sim.step(&SimInputs {
            trigger: step == 0,
            trigger_events: if step == 0 { 1 } else { 0 },
            ..SimInputs::default()
        });
        if sim.weapons.cannon < previous_ammo {
            if let Some(youngest) = sim
                .objects
                .iter()
                .filter(|object| object.behavior == Behavior::Bullet)
                .min_by_key(|object| object.age)
            {
                vertical_shot = Some((youngest.x, youngest.z, youngest.alt));
            }
            break;
        }
    }
    let (dx, dz, dalt) = vertical_shot.expect("the vertical shot spawned");
    assert!(
        dalt > 8 * 87_381,
        "vertical barrel: the round spawns high above the pivot, alt={dalt}"
    );
    // The capture happens after up to a tick of integration travel; the
    // player-facing visual-match bias tilts even a vertical launch, so the
    // horizontal tolerance carries one tick of biased drift on top of the
    // collapsed reach.
    assert!(
        dz.abs() < 6 * 87_381 && dx.abs() < 6 * 87_381,
        "vertical barrel: the forward reach collapses, dx={dx} dz={dz}"
    );
}

#[test]
fn player_ground_multi_barrel_mounts_alternate_per_shot() {
    // Roster mount tables walk one entry per accepted shot: a twin-mount
    // weapon alternates its rounds one foot either side of the centerline,
    // which is how the 2S6M's side-by-side cannons and the ZSU's quad
    // cradle distribute fire across the visual barrels.
    const TWIN_WEAPONS: &[crate::vehicle::GroundWeaponProfile] = &[crate::vehicle::GroundWeaponProfile {
        slot: WeaponSlot::Cannon,
        discharge: crate::vehicle::GroundDischargeKind::Gun1,
        damage: crate::vehicle::GroundWeaponDamage::TRACER,
        gun_class: None,
        cadence_ticks: 1,
        capacity: 100,
        mounts: &[
            [-65536, -655360, 0],  // left barrel:  x -1ft, fwd 10ft
            [65536, -655360, 0],   // right barrel: x +1ft
        ],
        muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
    }];
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    // The roster table overrides the model attachments entirely; the gun
    // part carries none here.
    spawn_muzzled_player(&mut sim, Vec::new(), TWIN_WEAPONS, 12);
    let shots = collect_bullet_positions(&mut sim, 9);
    assert!(shots.len() >= 2, "two presses fire two rounds, got {}", shots.len());
    let (x0, _, _) = shots[0];
    let (x1, _, _) = shots[1];
    let separation = (x1 - x0).abs();
    assert!(
        (separation - 2 * 87_381).abs() < 87_381 / 4,
        "consecutive rounds alternate one foot either side: separation {separation} units"
    );
    if shots.len() >= 3 {
        let (x2, _, _) = shots[2];
        assert_eq!(
            (x2 - x0).abs() < 87_381 / 4,
            true,
            "the third round returns to the first barrel, x0={x0} x2={x2}"
        );
    }
}

#[test]
fn player_ground_bolt_trajectory_matches_turret_elevation() {
    // The barrel direction is the servoed gun joint plus the mesh-authored
    // rest elevation carried on the turret profile: rounds launch along the
    // physical barrel, so the visual barrels and the ballistics can never
    // diverge no matter how the mesh is cranked at rest.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    const WEAPONS: &[crate::vehicle::GroundWeaponProfile] = &[crate::vehicle::GroundWeaponProfile {
        slot: WeaponSlot::Cannon,
        discharge: crate::vehicle::GroundDischargeKind::Gun1,
        damage: crate::vehicle::GroundWeaponDamage::TRACER,
        gun_class: None,
        cadence_ticks: 1,
        capacity: 100,
        mounts: &[],
        muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
    }];
    let player_id = spawn_muzzled_player(&mut sim, vec![[0, -10 * 65536, 0]], WEAPONS, 60);
    // Crank the rest angle like the ZSU's mesh: 25 degrees up at zero joint.
    let rest = cg_mission::oracle_angle_degrees(25) as i32;
    if let crate::vehicle::PlayerPlatform::Ground(mut profile) = sim.player_platform {
        let mut turret = profile.turret.unwrap();
        turret.gun_rest_elevation = rest;
        // The joint rail must leave room for the barrel to stay inside the
        // joint pitch limit: barrels at 60 degrees means joint at 35.
        turret.pitch_max = cg_mission::oracle_angle_degrees(60) as i32;
        profile.turret = Some(turret);
        sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    }
    let slew_up = SimInputs {
        ground: crate::vehicle::GroundControlInput {
            turret_pitch: 1020,
            ..crate::vehicle::GroundControlInput::default()
        },
        ..SimInputs::default()
    };
    for _ in 0..400 {
        sim.step(&slew_up);
    }
    let servo = sim.ground_ai_state(player_id).unwrap().actual_turret_pitch;
    // The authored rails are physical barrel angles: the joint tops out at
    // the 60-degree barrel rail minus the 25-degree mesh rest, i.e. 35.
    let servo_deg = servo as f64 / f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE);
    assert!(
        (servo_deg - 35.0).abs() < 3.0,
        "the joint converges to the barrel rail minus the mesh rest, got {servo_deg:.2}"
    );
    for _ in 0..4 {
        sim.step(&SimInputs {
            trigger: true,
            ..SimInputs::default()
        });
    }
    let youngest = sim
        .objects
        .iter()
        .filter(|object| object.behavior == Behavior::Bullet)
        .min_by_key(|object| object.age)
        .expect("held fire spawns rounds");
    let horizontal = ((youngest.vx * youngest.vx + youngest.vz * youngest.vz) as f64).sqrt();
    let launch_deg = (youngest.vy as f64 / horizontal).atan().to_degrees();
    // Launch angle is joint servo plus the mesh rest elevation - 60
    // degrees here, the physical barrel rail the servo was clamped against.
    let barrel_deg = servo_deg + 25.0;
    assert!(
        (launch_deg - barrel_deg).abs() < 1.5,
        "launch angle tracks joint servo plus mesh rest elevation: servo={servo_deg:.2} launch={launch_deg:.2} expected={barrel_deg:.2}"
    );
}

fn spawn_hellfire_ground_sim() -> (Sim, ObjectId) {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut profile = test_drive_profile(crate::vehicle::GroundChassisKind::Tracked);
    profile.weapons = Box::leak(Box::new([
        crate::vehicle::GroundWeaponProfile {
            slot: WeaponSlot::Hellfires,
            discharge: crate::vehicle::GroundDischargeKind::Atgm,
            damage: crate::vehicle::GroundWeaponDamage::ATGM,
            gun_class: None,
            cadence_ticks: 72,
            capacity: 2,
            mounts: &[],
            muzzle_velocity: crate::vehicle::muzzle_velocity_fps(600),
        },
    ]));
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let mut object = ground_vehicle(15, 0x43);
    object.hull = 30;
    let player_id = sim.objects.spawn_player(object);
    sim.player = Some(player_id);
    sim.configure_ground_vehicle(player_id, profile.move_verb, 0, 0);
    // Real missions seat the missile on the turret rail several feet above
    // the terrain contact point through the byte-extracted attachment
    // chain; without the registration the harness would spawn the round at
    // the ground-contact origin and any level launch would lawn-dart
    // instantly, which is a harness artifact rather than gameplay.
    register_turret_vehicle_type(&mut sim, player_id);
    sim.weapons.hellfires = 2;
    sim.weapon_capacity.hellfires = 2;
    sim.selected_weapon = WeaponSlot::Hellfires;
    (sim, player_id)
}

#[test]
fn player_ground_hellfire_discharge_spawns_beam_riding_atgm() {
    // The M3 Bradley's heavy anti-armor reserve: the ATGM discharge on
    // the Hellfires ammo lane spawns the beam-riding Behavior::Hellfire
    // missile (100-damage payload). The round captures no target link and
    // no loft/terminal lanes: it rides the barrel sightline, so the turret
    // lock-on baseline - not the missile - is what tracks a held sightline.
    let (mut sim, player_id) = spawn_hellfire_ground_sim();
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        ..SimInputs::default()
    });
    assert_eq!(
        sim.weapons.hellfires, 1,
        "the hellfire press consumes exactly one round, hellfires={}",
        sim.weapons.hellfires
    );
    assert_ne!(
        sim.objects.get(player_id).unwrap().dynamics.beam_flags
            & crate::helicopter_dynamics::BEAM_FLAG_CAPABLE,
        0,
        "the ground ATGM advertises beam-riding capability to the HUD"
    );
    let missile = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Hellfire)
        .expect("the discharge spawns a Behavior::Hellfire missile");
    assert_eq!(
        missile.hull, 100,
        "the hellfire round carries the 100-damage heavy payload"
    );
    let state = sim
        .missile_states
        .values()
        .next()
        .expect("the beam round links guidance state");
    assert!(state.beam_rider, "the ground hellfire discharge is a beam rider");
    assert_eq!(state.own_target, -1, "no target object is ever captured");
    assert_eq!(state.loft_bias, 0);
    assert_eq!(state.half_range, 0);
    assert!(
        sim.objects
            .iter()
            .all(|object| object.behavior != Behavior::Stinger),
        "no fire-and-forget stinger is spawned in its place"
    );
}

#[test]
fn player_ground_beam_lanes_track_the_barrel_direction() {
    // On flat ground with a level hull the composed barrel direction is
    // exactly hull attitude plus turret angles, so the designator lanes the
    // scan turn maintains must equal the turret servos: yaw for yaw, and
    // joint plus rest elevation for pitch.
    let (mut sim, player_id) = spawn_hellfire_ground_sim();
    let turret_yaw = cg_mission::oracle_angle_degrees(30);
    {
        let key = object_key(player_id.index, player_id.generation);
        let mut ai_state = sim.ground_ai.get(&key).copied().expect("player ground AI registered");
        ai_state.actual_turret_yaw = turret_yaw;
        sim.ground_ai.insert(key, ai_state);
    }
    sim.step(&SimInputs::default());
    let object = sim.objects.get(player_id).unwrap();
    let rest = match sim.player_platform {
        crate::vehicle::PlayerPlatform::Ground(profile) => profile
            .turret
            .map(|turret| turret.gun_rest_elevation)
            .unwrap_or(0),
        crate::vehicle::PlayerPlatform::Aircraft(_) => 0,
    };
    // The scan turn's fire-control servo runs before the beam-lane update.
    // With no held trim or lock the injected yaw is already chasing the
    // zero demand during this tick, so compare against the live servo the
    // beam actually mirrored rather than the pre-step value.
    let actual_turret_yaw = sim
        .ground_ai_state(player_id)
        .expect("player ground AI registered")
        .actual_turret_yaw;
    let actual_turret_yaw = actual_turret_yaw as i32;
    let yaw_error = (object.dynamics.beam_yaw_offset - actual_turret_yaw).abs();
    assert!(
        yaw_error <= actual_turret_yaw / 100 + 1,
        "the beam yaw lane tracks the live turret servo within a percent: offset={:#x} turret={actual_turret_yaw:#x} hull_yaw={:#x}",
        object.dynamics.beam_yaw_offset,
        object.yaw
    );
    // The harness vehicle is stationary on flat terrain: the joint servo
    // sits at zero, so the barrel pitch is the mesh rest elevation alone.
    let pitch_error = (object.dynamics.beam_pitch_offset - rest).abs();
    assert!(
        pitch_error <= rest.abs() / 100 + 64,
        "the beam pitch lane tracks joint zero plus rest elevation within a percent: offset={:#x} expected={rest:#x}",
        object.dynamics.beam_pitch_offset
    );
}

#[test]
fn player_ground_beam_atgm_sustains_level_beam_flight() {
    // Ground-launch regression: a beam rider fired level from a vehicle
    // rail only a few feet above the terrain must survive the unguided
    // boost phase and then hold the horizontal beam instead of sagging
    // into the dirt. The angle-of-attack feedforward - nose above the
    // flight path by the lag angle - is what makes a level equilibrium
    // exist at all: the thrust line must carry the half-gravity budget
    // continuously, or there is no attitude that both holds the beam and
    // stays airborne.
    let (mut sim, player_id) = spawn_hellfire_ground_sim();
    let launcher = sim.objects.get(player_id).unwrap();
    let launch_beam_alt = launcher.alt;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        ..SimInputs::default()
    });
    let spawn_alt = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Hellfire)
        .expect("the discharge spawns a beam missile")
        .alt;
    assert!(
        spawn_alt > launch_beam_alt,
        "the rail seats the round above the hull ground-contact origin"
    );
    for tick in 0..180 {
        sim.step(&SimInputs::default());
        let alive = sim
            .objects
            .iter()
            .any(|object| object.behavior == Behavior::Hellfire);
        assert!(alive, "the beam rider lawn-darted at tick {tick}");
    }
    let missile = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Hellfire)
        .unwrap();
    let beam_height = i64::from((spawn_alt - missile.alt).abs());
    assert!(
        beam_height < cg_mission::position_units_for_feet(4),
        "after three seconds the round holds within four feet of the level beam, height delta {}ft",
        beam_height / cg_mission::position_units_for_feet(1)
    );
}

/// Angular error in oracle degrees between the beam lanes' composed world
/// direction and the exact muzzle-to-victim-centre direction.
fn beam_to_victim_error_degrees(sim: &Sim, player_id: ObjectId, victim_id: ObjectId) -> (f64, f64) {
    let object = sim.objects.get(player_id).unwrap();
    let victim = sim.objects.get(victim_id).unwrap();
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    let muzzle = sim.ground_muzzle_position(
        player_id.index,
        object,
        &ai_state,
        crate::sim::ground::GroundWeapon::Gun3,
    );
    let centre = sim
        .collision_profile_at(victim_id.index, victim)
        .vertical_center();
    let delta_x = i64::from(crate::sim::position_delta32(victim.x, muzzle.0));
    let delta_z = i64::from(crate::sim::position_delta32(victim.z, muzzle.1));
    let delta_y = i64::from(crate::sim::position_delta32(victim.alt + centre, muzzle.2));
    let expected_yaw = crate::sim::bearing32(delta_x, delta_z);
    let horiz = crate::sim::octagonal_hdist(delta_x, delta_z);
    let (expected_pitch, _) = crate::sim::elevation32(delta_y, horiz);
    let beam_yaw = object.yaw.wrapping_add(object.dynamics.beam_yaw_offset as u32);
    let beam_pitch = (object.pitch).wrapping_add(object.dynamics.beam_pitch_offset as u32);
    let degree = 4_294_967_296.0 / 360.0;
    let yaw_error = (beam_yaw.wrapping_sub(expected_yaw) as i32) as f64 / degree;
    let pitch_error = (beam_pitch as i32).wrapping_sub(expected_pitch) as f64 / degree;
    (yaw_error, pitch_error)
}

/// Barrel direction error in degrees: hull yaw plus the live turret servo,
/// composed on the level harness hull, versus the victim centre.
fn barrel_to_victim_yaw_error_degrees(sim: &Sim, player_id: ObjectId, victim_id: ObjectId) -> f64 {
    let object = sim.objects.get(player_id).unwrap();
    let victim = sim.objects.get(victim_id).unwrap();
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    let delta_x = i64::from(crate::sim::position_delta32(victim.x, object.x));
    let delta_z = i64::from(crate::sim::position_delta32(victim.z, object.z));
    let expected_yaw = crate::sim::bearing32(delta_x, delta_z);
    let barrel_yaw = object.yaw.wrapping_add(ai_state.actual_turret_yaw);
    let degree = 4_294_967_296.0 / 360.0;
    (barrel_yaw.wrapping_sub(expected_yaw) as i32) as f64 / degree
}

fn spawn_beam_snap_scenario() -> (Sim, ObjectId, ObjectId) {
    let (mut sim, player_id) = spawn_hellfire_ground_sim();
    // Victim dead ahead at ground level. The muzzle sits only a few feet
    // above it, so the flat aim depression is well inside the snap cone.
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -i64::from(cg_mission::position_units_for_feet(800));
    victim.hull = 5000;
    let victim_id = sim.objects.spawn(victim);
    sim.current_target = Some(victim_id);
    (sim, player_id, victim_id)
}

fn trim_inputs(deflection: i32) -> SimInputs {
    SimInputs {
        ground: crate::vehicle::GroundControlInput {
            turret_yaw: deflection,
            ..crate::vehicle::GroundControlInput::default()
        },
        ..SimInputs::default()
    }
}

#[test]
fn player_ground_beam_snap_holds_the_target_despite_trimmed_barrel() {
    // Snap-cone regression: with a live lock inside the aperture the beam
    // must sit exactly on the victim even when the player has trimmed the
    // barrel a few degrees off - servo lag, deliberate trim, or target
    // maneuvering must not cost the shot while the error stays inside the
    // cone. The barrel error itself proves the beam is doing work the
    // barrel is not.
    let (mut sim, player_id, victim_id) = spawn_beam_snap_scenario();
    for _ in 0..200 {
        sim.step(&SimInputs::default());
    }
    // Trim roughly two degrees off the victim and let the servo settle.
    for _ in 0..2 {
        sim.step(&trim_inputs(1020));
    }
    for _ in 0..120 {
        sim.step(&SimInputs::default());
    }
    let barrel_error = barrel_to_victim_yaw_error_degrees(&sim, player_id, victim_id).abs();
    assert!(
        barrel_error > 1.0,
        "the trim must leave the barrel measurably off the victim, error={barrel_error:.2}"
    );
    let (yaw_error, pitch_error) = beam_to_victim_error_degrees(&sim, player_id, victim_id);
    assert!(
        yaw_error.abs() < 0.3 && pitch_error.abs() < 0.3,
        "inside the snap cone the beam sits exactly on the victim despite the trimmed barrel: yaw={yaw_error:.2} pitch={pitch_error:.2}"
    );
    let flags = sim.objects.get(player_id).unwrap().dynamics.beam_flags;
    assert_ne!(
        flags & crate::helicopter_dynamics::BEAM_FLAG_SNAP,
        0,
        "the snap state advertises to the HUD"
    );
    // Lock loss releases the beam back onto the bare barrel sightline.
    sim.current_target = None;
    for _ in 0..120 {
        sim.step(&SimInputs::default());
    }
    let object = sim.objects.get(player_id).unwrap();
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    let residual = object
        .dynamics
        .beam_yaw_offset
        .wrapping_sub(ai_state.actual_turret_yaw as i32);
    let degree = 4_294_967_296.0 / 360.0;
    assert!(
        (residual as f64 / degree).abs() < 0.3,
        "after lock loss the beam slews back onto the barrel, residual={:.2}",
        residual as f64 / degree
    );
    assert_eq!(
        object.dynamics.beam_flags
            & (crate::helicopter_dynamics::BEAM_FLAG_SNAP | crate::helicopter_dynamics::BEAM_FLAG_ASSIST),
        0,
        "assist and snap clear with the lock"
    );
}

#[test]
fn player_ground_beam_outside_aperture_is_the_bare_barrel() {
    // Aperture-boundary regression: trimmed well outside the magnetism
    // cone the beam receives no pull at all - the lanes are exactly the
    // barrel direction, and only the lock flag remains. This is the
    // player-override path: stick input always wins once it carries the
    // sightline out of the aperture.
    let (mut sim, player_id, victim_id) = spawn_beam_snap_scenario();
    for _ in 0..200 {
        sim.step(&SimInputs::default());
    }
    // Ten degrees of trim is outside the ±7 degree magnetism cone.
    for _ in 0..10 {
        sim.step(&trim_inputs(1020));
    }
    for _ in 0..200 {
        sim.step(&SimInputs::default());
    }
    let (yaw_error, _) = beam_to_victim_error_degrees(&sim, player_id, victim_id);
    assert!(
        yaw_error.abs() > 5.0,
        "the beam must stay with the trimmed barrel outside the aperture, yaw error={yaw_error:.2}"
    );
    let object = sim.objects.get(player_id).unwrap();
    let ai_state = sim.ground_ai_state(player_id).unwrap();
    let lane_delta = object
        .dynamics
        .beam_yaw_offset
        .wrapping_sub(ai_state.actual_turret_yaw as i32);
    let degree = 4_294_967_296.0 / 360.0;
    assert!(
        (lane_delta as f64 / degree).abs() < 0.3,
        "outside the cone the lanes are the bare barrel direction, delta={:.2}",
        lane_delta as f64 / degree
    );
    let flags = object.dynamics.beam_flags;
    assert_ne!(flags & crate::helicopter_dynamics::BEAM_FLAG_LOCK, 0);
    assert_eq!(
        flags & (crate::helicopter_dynamics::BEAM_FLAG_SNAP | crate::helicopter_dynamics::BEAM_FLAG_ASSIST),
        0,
        "no assist advertises outside the aperture"
    );
}

#[test]
fn player_ground_target_scan_centres_on_the_turret_direction() {
    // Scan-cone regression: the player target scan on a ground vehicle
    // must centre its aperture on the composed turret direction, not the
    // hull nose. A target dead astern is outside the cone while the
    // turret is centred, and inside it once the turret traverses aft.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    let half_turn = 1u32 << 31;
    {
        let key = object_key(player_id.index, player_id.generation);
        let mut ai_state = sim.ground_ai.get(&key).copied().expect("player ground AI registered");
        ai_state.actual_turret_yaw = 0;
        sim.ground_ai.insert(key, ai_state);
    }
    // Victim dead astern: positive z is behind the yaw-0 hull nose.
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = 5_000_000;
    victim.hull = 500;
    let victim_id = sim.objects.spawn(victim);
    let centred = sim.diagnose_player_scan_candidate(
        victim_id.index,
        crate::sim::ScanDiagnosticMode::Circular,
    );
    assert!(
        !centred.accepted,
        "a dead-astern target is outside the cone while the turret is centred"
    );
    {
        let key = object_key(player_id.index, player_id.generation);
        let mut ai_state = sim.ground_ai.get(&key).copied().expect("player ground AI registered");
        ai_state.actual_turret_yaw = half_turn;
        sim.ground_ai.insert(key, ai_state);
    }
    let traversed = sim.diagnose_player_scan_candidate(
        victim_id.index,
        crate::sim::ScanDiagnosticMode::Circular,
    );
    assert!(
        traversed.accepted,
        "traversing the turret aft brings the astern target into the scan cone"
    );
}

#[test]
fn player_ground_scan_profile_controls_horizontal_angle_and_range() {
    // Balance-abstraction regression: the same candidate sits outside the
    // stock ±26.565 degree circular scan at a 30 degree bearing, inside a
    // widened cone, and outside a narrowed one. Independently, the scan
    // profile's sensor-range multiplier scales the observer-side detection
    // radius instead of falling back to the aircraft compatibility lane.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (_player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    let mut victim = ground_vehicle(0, 0x42);
    victim.x = 3_000_000;
    victim.z = -5_000_000;
    victim.hull = 500;
    let victim_id = sim.objects.spawn(victim);

    let stock = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Circular);
    assert!(!stock.accepted, "30 degrees is outside the stock circular scan");
    assert_eq!(stock.first_rejection, Some(crate::sim::ScanRejectReason::HorizontalAperture));

    let crate::vehicle::PlayerPlatform::Ground(mut profile) = sim.player_platform else {
        panic!("ground harness platform")
    };
    profile.scan.circular_half_angle = cg_mission::oracle_angle_degrees(40) as i32;
    profile.scan.sensor_range_scale = crate::vehicle::FIXED_ONE + crate::vehicle::FIXED_ONE / 2;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);

    let widened = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Circular);
    assert!(widened.accepted, "30 degrees is inside a ±40 degree custom scan");
    let expected_radius = ((stock.detection_radius as u64
        * (crate::vehicle::FIXED_ONE + crate::vehicle::FIXED_ONE / 2) as u32 as u64)
        >> 16) as u32;
    assert_eq!(
        widened.detection_radius, expected_radius,
        "the ground scan profile scales observer detection range"
    );

    profile.scan.circular_half_angle = cg_mission::oracle_angle_degrees(20) as i32;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let narrowed = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Circular);
    assert!(!narrowed.accepted, "30 degrees is outside a ±20 degree custom scan");
    assert_eq!(narrowed.first_rejection, Some(crate::sim::ScanRejectReason::HorizontalAperture));
}

#[test]
fn player_ground_scan_profile_controls_vertical_angle() {
    // The stock vertical tolerance is slope 4 (about ±75.964 degrees).
    // A target at slope 5 is just outside it, inside a ±80 degree custom
    // envelope, and outside a ±70 degree envelope.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let (_player_id, _) = spawn_player_ground(&mut sim, crate::vehicle::GroundChassisKind::Tracked);
    let mut victim = ground_vehicle(0, 0x42);
    victim.z = -5_000_000;
    victim.alt = 25_000_000;
    victim.hull = 500;
    let victim_id = sim.objects.spawn(victim);

    let stock = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Circular);
    assert!(!stock.accepted, "slope 5 is outside the stock vertical scan");
    assert_eq!(stock.first_rejection, Some(crate::sim::ScanRejectReason::VerticalTolerance));

    let crate::vehicle::PlayerPlatform::Ground(mut profile) = sim.player_platform else {
        panic!("ground harness platform")
    };
    profile.scan.vertical_half_angle = cg_mission::oracle_angle_degrees(80) as i32;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let widened = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Circular);
    assert!(widened.accepted, "slope 5 is inside a ±80 degree vertical scan");

    profile.scan.vertical_half_angle = cg_mission::oracle_angle_degrees(70) as i32;
    sim.player_platform = crate::vehicle::PlayerPlatform::Ground(profile);
    let narrowed = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Circular);
    assert!(!narrowed.accepted, "slope 5 is outside a ±70 degree vertical scan");
    assert_eq!(narrowed.first_rejection, Some(crate::sim::ScanRejectReason::VerticalTolerance));
    let memory = sim.diagnose_player_scan_candidate(victim_id.index, crate::sim::ScanDiagnosticMode::Memory);
    assert!(
        !memory.accepted,
        "a customized ground vertical aperture also constrains target-memory scans"
    );
    assert_eq!(memory.first_rejection, Some(crate::sim::ScanRejectReason::VerticalTolerance));
}

#[test]
fn hull_frame_aim_extraction_round_trips_on_rolled_attitudes() {
    // Lock-on geometry regression: the fire-control solution rotates the
    // world target direction into the hull frame through the transpose
    // rotation and extracts bearing/elevation there. The extraction must
    // invert the hull-attitude composition: re-composing the extracted
    // turret/gun angles through the transform stack must reproduce the
    // original world direction on any hull attitude, or the lock-on aim
    // walks off the target whenever the chassis sits on a slope.
    use cg_mission::{inverse_rotate_vector, rotate_transform_stack, RotationTrig, TransformEntry};
    let turn = 4_294_967_296i64;
    for (pitch_deg, roll_deg, yaw_deg) in [
        (0i64, 0i64, 0i64),
        (0, 45, 0),
        (20, -30, 130),
        (-15, 60, 295),
        (30, 0, 75),
    ] {
        let hull = TransformEntry {
            pitch: (pitch_deg * turn / 360) as u32,
            roll: (roll_deg * turn / 360) as u32,
            yaw: (yaw_deg * turn / 360) as u32,
        };
        // World-space target direction: ahead-left and slightly up, the
        // same shape the fire-control delta vector takes.
        let world = [-400_000i32, 900_000, 120_000];
        let hull_frame = inverse_rotate_vector(world, RotationTrig::for_entry(hull));
        let turret_yaw = super::super::bearing32(i64::from(hull_frame[0]), i64::from(hull_frame[1]));
        let horiz = super::super::octagonal_hdist(i64::from(hull_frame[0]), i64::from(hull_frame[1]));
        let (gun_pitch, _) = super::super::elevation32(i64::from(hull_frame[2]), horiz);
        let recomposed = rotate_transform_stack(
            0,
            -0x2000_0000,
            0,
            &[
                hull,
                TransformEntry { pitch: 0, roll: 0, yaw: turret_yaw },
                TransformEntry { pitch: gun_pitch as u32, roll: 0, yaw: 0 },
            ],
            3,
        );
        // Compare directions, not magnitudes: normalize both and demand
        // agreement within fixed-point extraction truncation (the
        // octagonal horizontal magnitude costs a few percent of elevation
        // fidelity at steep angles, hence the generous tolerance).
        let norm = |v: [i32; 3]| -> [f64; 3] {
            let len = ((v[0] as f64).powi(2) + (v[1] as f64).powi(2) + (v[2] as f64).powi(2)).sqrt();
            [v[0] as f64 / len, v[1] as f64 / len, v[2] as f64 / len]
        };
        let want = norm(world);
        let got = norm([recomposed.0, recomposed.1, recomposed.2]);
        for axis in 0..3 {
            assert!(
                (want[axis] - got[axis]).abs() < 0.02,
                "hull ({pitch_deg},{roll_deg},{yaw_deg}) axis {axis}: want {:.4} got {:.4}",
                want[axis],
                got[axis]
            );
        }
    }
}
