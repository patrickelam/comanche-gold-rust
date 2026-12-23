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
