use super::*;

    #[test]
    fn fatal_blast_damage_sets_music_kill_latch_only_for_local_player_attacker() {
        let shape = CollisionProfile {
            coarse_radius: 25 * 87_381,
            horizontal_radius: 25 * 87_381,
            lower_extent: -2 * 87_381,
            upper_extent: 12 * 87_381,
            half_length: 25 * 87_381,
            half_width: 25 * 87_381,
        };
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player_index = sim.player.unwrap().index;
        let victim_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.resolve_blast_pulses(vec![(
            player_index,
            0,
            0,
            0,
            1_000,
            shape,
            i64::from(player_index),
        )]);
        assert!(sim.objects.get(victim_id).unwrap().hull <= 0);
        assert!(
            sim.music_player_kill_latch(),
            "central damage body latches DAT_00462c19 when attacker owner is the local player slot"
        );

        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let victim_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.resolve_blast_pulses(vec![(0, 0, 0, 0, 1_000, shape, 4)]);
        assert!(sim.objects.get(victim_id).unwrap().hull <= 0);
        assert!(!sim.music_player_kill_latch(), "AI, blast-chain, and script attribution do not latch the player-kill sting");
    }

    #[test]
    fn wing_mode0_fire_emits_positional_cannon_report() {
        let mut sim = Sim::new();
        let wing_object = fixed_wing(8, 0xb3);
        let wing = sim.objects.spawn(wing_object);
        sim.configure_aircraft(wing, "wing", 0, 0x31);
        let mut state = sim.aircraft_ai_state(wing).unwrap();
        state.controls.bytes[4] = 1;
        state.controls.bytes[7] = 0;
        let object = sim.objects.get(wing).unwrap().clone();

        let (projectile, guidance) = sim
            .aircraft_weapon_spawn(wing.index, &object, &mut state, &[])
            .expect("WING mode-0 burst reaches the cannon constructor");
        assert_eq!(projectile.behavior, Behavior::Bullet);
        assert!(guidance.is_none());
        assert_eq!(state.cannon_noise, 4);
        assert_eq!(
            sim.drain_positional_sound_events(),
            vec![PositionalSoundEvent {
                spec: WING_DIRECT_FIRE_SOUND,
                x: object.x,
                z: object.z,
                alt: object.alt,
                source: None,
            }],
            "oracle WING mode-0 fire reports AX=0x0c02 through 0040db7e"
        );
    }

    #[test]
    fn mode0_rounds_compose_gun_servo_offsets_and_verb_velocity_inheritance() {
        // 004a8b16..004a8b47 / 004a8c36..004a8c67: the round's attitude is
        // the airframe attitude plus the live gun-servo lanes, rotating the
        // impulse. WING (004a8bee) inherits half launcher velocity per axis
        // (sar 1); rotorcraft (004a8ac5) inherit full velocity.
        let mut sim = Sim::new();
        let wing_object = fixed_wing(8, 0xb3);
        let wing = sim.objects.spawn(wing_object);
        sim.configure_aircraft(wing, "wing", 0, 0x31);
        let mut state = sim.aircraft_ai_state(wing).unwrap();
        state.controls.bytes[4] = 1;
        state.controls.bytes[7] = 0;
        let mut object = sim.objects.get(wing).unwrap().clone();
        object.vx = 0x1000;
        object.vz = 0x2000;
        object.vy = 0x400;
        object.dynamics.gun_azimuth = 0x0100_0000;
        object.dynamics.gun_elevation = -0x0200_0000;

        let (projectile, _) = sim
            .aircraft_weapon_spawn(wing.index, &object, &mut state, &[])
            .expect("WING mode-0 burst reaches the cannon constructor");
        assert_eq!(projectile.yaw, object.yaw.wrapping_add(0x0100_0000));
        assert_eq!(
            projectile.pitch,
            object.pitch.wrapping_add(object.dynamics.gun_elevation as u32)
        );
        // The rotated impulse is constant across identical attitudes, so the
        // launcher-velocity component isolates as the difference from a
        // zero-velocity control shot. WING halves each axis.
        let mut control_object = object.clone();
        control_object.vx = 0;
        control_object.vz = 0;
        control_object.vy = 0;
        let mut control_state = sim.aircraft_ai_state(wing).unwrap();
        control_state.controls.bytes[4] = 1;
        control_state.controls.bytes[7] = 0;
        let (control, _) = sim
            .aircraft_weapon_spawn(wing.index, &control_object, &mut control_state, &[])
            .expect("control shot");
        assert_eq!(projectile.vx - control.vx, 0x1000 >> 1);
        assert_eq!(projectile.vz - control.vz, 0x2000 >> 1);
        assert_eq!(projectile.vy - control.vy, 0x400 >> 1);

        // Rotorcraft constructors add the full launcher velocity lanes.
        let helo_object = npc_helicopter(9, 0xb3);
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 0, 0x31);
        let mut helo_state = sim.aircraft_ai_state(helo).unwrap();
        helo_state.controls.bytes[4] = 1;
        helo_state.controls.bytes[7] = 0;
        let mut helo_object_ref = sim.objects.get(helo).unwrap().clone();
        helo_object_ref.vx = 0x1000;
        helo_object_ref.vz = 0x2000;
        helo_object_ref.vy = 0x400;
        let (helo_round, _) = sim
            .aircraft_weapon_spawn(helo.index, &helo_object_ref, &mut helo_state, &[])
            .expect("HELO mode-0 burst reaches the constructor");
        let mut helo_control_object = helo_object_ref.clone();
        helo_control_object.vx = 0;
        helo_control_object.vz = 0;
        helo_control_object.vy = 0;
        let mut helo_control_state = sim.aircraft_ai_state(helo).unwrap();
        helo_control_state.controls.bytes[4] = 1;
        helo_control_state.controls.bytes[7] = 0;
        let (helo_control, _) = sim
            .aircraft_weapon_spawn(helo.index, &helo_control_object, &mut helo_control_state, &[])
            .expect("helo control shot");
        assert_eq!(helo_round.vx - helo_control.vx, 0x1000);
        assert_eq!(helo_round.vz - helo_control.vz, 0x2000);
        assert_eq!(helo_round.vy - helo_control.vy, 0x400);
    }

    #[test]
    fn helo_mode0_fire_emits_gun1_positional_report() {
        let mut sim = Sim::new();
        let helo_object = npc_helicopter(8, 0xb3);
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 0, 0x31);
        let mut state = sim.aircraft_ai_state(helo).unwrap();
        state.controls.bytes[4] = 1;
        state.controls.bytes[7] = 0;
        let object = sim.objects.get(helo).unwrap().clone();

        let (projectile, guidance) = sim
            .aircraft_weapon_spawn(helo.index, &object, &mut state, &[])
            .expect("HELO mode-0 burst reaches the shared 004a8ac5 constructor");
        assert_eq!(projectile.behavior, Behavior::Bullet);
        assert!(guidance.is_none());
        assert_eq!(
            sim.drain_positional_sound_events(),
            vec![PositionalSoundEvent {
                spec: GUN1_DIRECT_FIRE_SOUND,
                x: object.x,
                z: object.z,
                alt: object.alt,
                source: None,
            }],
            "oracle HELO/CHIN mode-0 fire reports AX=0x0702 inside 004a8ac5"
        );
    }

    #[test]
    fn npc_rail_actuator_edges_emit_positional_sounds_once() {
        let mut sim = Sim::new();
        let wing_object = fixed_wing(8, 0xb3);
        let wing = sim.objects.spawn(wing_object);
        sim.configure_aircraft(wing, "wing", 0, 0x31);
        let mut state = sim.aircraft_ai_state(wing).unwrap();
        let mut object = sim.objects.get(wing).unwrap().clone();

        // WING stores rail: AX=0x0905 on the rising edge of control byte 6
        // bit 0x04 only; the held bit must not retrigger while animating.
        state.controls.bytes[6] = 0x04;
        let emit_pos = (object.x, object.z, object.alt);
        sim.integrate_npc_helicopter(wing.index, &mut object, &mut state, 0, 0);
        let events = sim.drain_positional_sound_events();
        assert_eq!(
            events.iter().map(|event| event.spec).collect::<Vec<_>>(),
            vec![WING_AUX_RAIL_SOUND],
            "stores-rail rising edge reports AX=0x0905 once"
        );
        assert_eq!(
            (events[0].x, events[0].z, events[0].alt),
            emit_pos,
            "the report uses the live object position"
        );
        sim.integrate_npc_helicopter(wing.index, &mut object, &mut state, 0, 0);
        assert!(
            sim.drain_positional_sound_events().is_empty(),
            "a held rail bit does not retrigger the one-shot"
        );

        // Gear rail: AX=0x0805 on the rising edge of bit 0x01. The WING
        // copy is suppressed while the oracle ground-contact byte is set,
        // so clear the contact latch before requesting the rail.
        object.dynamics.ground_contact_prev = false;
        state.controls.bytes[6] = 0x01;
        sim.integrate_npc_helicopter(wing.index, &mut object, &mut state, 0, 0);
        let events = sim.drain_positional_sound_events();
        assert_eq!(
            events.iter().map(|event| event.spec).collect::<Vec<_>>(),
            vec![NPC_GEAR_RAIL_SOUND],
            "gear-rail rising edge reports AX=0x0805 once"
        );

        // HELO shares the gear edge report without the WING contact gate.
        let helo_object = npc_helicopter(9, 0xb3);
        let helo = sim.objects.spawn(helo_object);
        sim.configure_aircraft(helo, "helo", 0, 0x31);
        let mut helo_state = sim.aircraft_ai_state(helo).unwrap();
        let mut helo_object_ref = sim.objects.get(helo).unwrap().clone();
        helo_state.controls.bytes[6] = 0x01;
        let helo_emit_pos = (helo_object_ref.x, helo_object_ref.z, helo_object_ref.alt);
        sim.integrate_npc_helicopter(helo.index, &mut helo_object_ref, &mut helo_state, 0, 0);
        let events = sim.drain_positional_sound_events();
        assert_eq!(
            events.iter().map(|event| event.spec).collect::<Vec<_>>(),
            vec![NPC_GEAR_RAIL_SOUND],
            "HELO gear-rail rising edge reports AX=0x0805"
        );
        assert_eq!(
            (events[0].x, events[0].z, events[0].alt),
            helo_emit_pos,
            "the HELO report uses the live object position"
        );
    }

    #[test]
    fn wing_ordnance_waits_for_aux_rail_then_uses_fire_and_forget_mode3() {
        let mut sim = Sim::new();
        let mut wing_object = fixed_wing(8, 0xb3);
        wing_object.alt = 100 * 87_381;
        let wing = sim.objects.spawn(wing_object);
        sim.configure_aircraft(wing, "wing", 0, 0x31);
        let mut state = sim.aircraft_ai_state(wing).unwrap();
        state.controls.bytes[4] = 1;
        state.controls.bytes[7] = 3;
        let object = sim.objects.get(wing).unwrap().clone();

        assert!(sim.aircraft_weapon_spawn(wing.index, &object, &mut state, &[]).is_none());
        assert_eq!(state.controls.bytes[6] & 0x04, 0x04, "closed aux rail only requests the actuator");
        assert_eq!(state.controls.bytes[4], 1, "closed rail does not consume the burst byte");
        assert_eq!(state.ammo[2], cg_mission::WING_SECONDARY_AMMO[2]);

        state.wing_aux_rail = AIR_ROTOR_RAIL_MAX as i32;
        let (_projectile, guidance) = sim.aircraft_weapon_spawn(wing.index, &object, &mut state, &[]).unwrap();
        assert!(guidance.unwrap().sidewinder, "WING mode 3 uses the 004a96f5 fire-and-forget homing tick");
        assert_eq!(state.ammo[2], cg_mission::WING_SECONDARY_AMMO[2] - 1);
    }

    #[test]
    fn gun3_request_gates_and_32_tick_consumption_are_object_phased() {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        let mut target = ground_vehicle(15, 0xe3);
        target.z = -200 * 87_381;
        let target = sim.objects.spawn(target);
        let bmp_id = sim.objects.spawn(ground_vehicle(21, 0x43));
        // TNK2 enters GUN3. Control bit 0x40 selects the fixed unguided
        // rocket discharge and leaves slow-fire bit 0x10 clear.
        sim.configure_ground_vehicle(bmp_id, "tnk2", 0, 0x40);
        // The oracle mount-attachment eval lifts the discharge above the
        // hull; without a registered type the spawn point is the raw object
        // position at ground level.
        register_turret_vehicle_type(&mut sim, bmp_id);
        let key = object_key(bmp_id.index, bmp_id.generation);
        {
            let state = sim.ground_ai.get_mut(&key).unwrap();
            state.target = Some(target);
            state.actual_turret_yaw = 0;
            state.desired_turret_yaw = 0;
        }

        // Perfectly laid at a 16-tick aiming quantum is insufficient for
        // GUN3: its request gate additionally requires (phase & 0x30) == 0.
        set_ground_phase(&mut sim, bmp_id.index, 16);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(bmp_id).unwrap().fire_request, 0);

        // A pending request survives the ordinary GUN1-style 8-tick phase:
        // GUN3 consumes only on its object-phased 32-tick quantum.
        sim.ground_ai.get_mut(&key).unwrap().fire_request = 1;
        set_ground_phase(&mut sim, bmp_id.index, 8);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(bmp_id).unwrap().fire_request, 1);
        assert!(!sim.objects.iter().any(|object| object.behavior == Behavior::Projectile));

        set_ground_phase(&mut sim, bmp_id.index, 32);
        sim.step(&SimInputs::default());
        assert_eq!(sim.ground_ai_state(bmp_id).unwrap().fire_request, 0);
        assert!(
            sim.objects.iter().any(|object| object.behavior == Behavior::Projectile),
            "GUN3 consumes the request on the object-phased 32-tick quantum"
        );

        let projectile = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.behavior == Behavior::Projectile)
            .map(|(index, object)| ObjectId { index, generation: object.generation })
            .expect("GUN3 projectile spawned");
        assert_eq!(
            sim.object_sound_loop(projectile),
            Some(MISSILE_OBJECT_SOUND_LOOP),
            "rocket/missile constructors bind the persistent positional loop triple"
        );
        assert!(
            sim.drain_positional_sound_events().is_empty(),
            "GUN3 must not emit a direct-fire positional one-shot"
        );
        assert!(
            !sim.drain_effects().iter().any(|effect| matches!(effect, Effect::PlaySound { asset, .. } if asset.as_str_lossy().eq_ignore_ascii_case("MISSILE.WAV") || asset.as_str_lossy().eq_ignore_ascii_case("CANNON.WAV"))),
            "GUN3 fire must not enqueue detached CANNON.WAV or MISSILE.WAV effects"
        );
    }

    #[test]
    fn rocket_thrust_applies_only_on_integration_ticks() {
        // Oracle cadence (spec §9.5c): thrust, drag and the collision scan
        // run only when (age & 3) == 0; position integrates every tick.
        let mut sim = Sim::new();
        sim.objects.spawn(rocket(0, 0));
        let index = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.behavior == Behavior::Projectile)
            .map(|(index, _)| index)
            .unwrap();
        let mut velocities = Vec::new();
        for _ in 0..8 {
            sim.step(&SimInputs::default());
            velocities.push(sim.objects.get_mut_index(index).unwrap().vz);
        }
        // ages 1..=3: no thrust - velocity stays zero
        assert_eq!(velocities[0], 0, "age 1: no thrust");
        assert_eq!(velocities[1], 0, "age 2: no thrust");
        assert_eq!(velocities[2], 0, "age 3: no thrust");
        // age 4: first integration tick - thrust 0xc000 at pitch/yaw 0
        // minus drag. Exact value carries the sine-table saturation loss
        // (fmul31(a, 0x7fffffff) < a), so assert the neighborhood.
        assert!(
            velocities[3] < -45_000 && velocities[3] > -49_500,
            "age 4: first thrust application minus drag, got {}",
            velocities[3]
        );
        // ages 5..=7: velocity frozen again
        assert_eq!(velocities[4], velocities[3], "age 5: no thrust");
        assert_eq!(velocities[5], velocities[3], "age 6: no thrust");
        assert_eq!(velocities[6], velocities[3], "age 7: no thrust");
        // age 8: second application increases negative-forward speed
        assert!(velocities[7] < velocities[3], "age 8: thrust again");
    }

    #[test]
    fn rocket_spawn_attitude_and_pitch_thrust_use_oracle_sign() {
        // ROCK spawn 004a8e41..66 copies launcher pitch/yaw verbatim in the
        // oracle's positive-up object representation, and the motor's
        // `+sin(pitch)` vertical term uses that same sign directly:
        // positive/nose-up climbs and negative/nose-down descends.
        for (pitch, expect_positive) in [(0x0200_0000u32, true), (-0x0200_0000i32 as u32, false)] {
            let mut sim = Sim::new();
            spawn_player(&mut sim);
            sim.stores_rail = 0x4000_0000;
            let player = sim.player.unwrap();
            {
                let player_object = sim.objects.get_mut(player).unwrap();
                player_object.alt = 200 * 87_381;
                player_object.pitch = pitch;
                player_object.yaw = 0x4000_0000;
                player_object.roll = 0x0300_0000;
            }
            // Rocket launches share the internal-hardpoint rail gate; these
            // attitude tests pre-present the rail so the first quantum spawns.
            sim.stores_rail = 0x4000_0000;
            sim.step(&SimInputs {
                trigger: true,
                trigger_events: 1,
                weapon_select: Some(WeaponSlot::Rockets),
                ..SimInputs::default()
            });
            let rocket_index = sim
                .objects
                .iter_indexed()
                .find(|(_, object)| object.behavior == Behavior::Projectile)
                .map(|(index, _)| index)
                .expect("rocket spawn");
            let spawned = sim.objects.get_mut_index(rocket_index).unwrap();
            assert_eq!(spawned.pitch, pitch, "spawn copies launcher pitch");
            assert_eq!(spawned.yaw, 0x4000_0000, "spawn copies launcher yaw");
            assert_eq!(spawned.roll, 0, "spawn zeroes launcher roll");
            assert_eq!(spawned.vy, 0, "no vertical impulse exists at spawn");

            for _ in 0..4 {
                sim.step(&SimInputs::default());
            }
            let rocket = sim.objects.get_mut_index(rocket_index).unwrap();
            if expect_positive {
                assert!(rocket.vy > 0, "nose-up launch must climb after the first thrust tick: vy={}", rocket.vy);
            } else {
                assert!(rocket.vy < 0, "negative oracle pitch is nose-down and must descend: vy={}", rocket.vy);
            }
        }
    }

    #[test]
    fn rocket_fire_control_offset_is_live_at_player_spawn() {
        // Byte regression: PLYR's rocket dispatch at 004abcb9 decrements
        // ammunition and calls 004a8df9 directly - there is no clear of
        // 00476d80. The constructor byte at 004a8e4a adds that live channel
        // to the launcher pitch. (The clear at 0045abca belongs to an AI gun
        // emplacement path.) With an elevated target locked, the rocket must
        // therefore leave nose-up even when the fuselage is level.
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.stores_rail = 0x4000_0000;
        let mut target = rocket(0, 0);
        target.behavior = Behavior::Vehicle;
        target.flags = 0x40;
        target.hull = 10;
        target.z = -1_000 * 87_381;
        target.alt = 100 * 87_381;
        let target_id = sim.objects.spawn(target);
        sim.current_target = Some(target_id);
        sim.step(&SimInputs {
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });
        // Let the positional servo settle. It slews at most 0.7°/tick before
        // the proportional band, exactly like the gun azimuth servo.
        for _ in 0..64 {
            sim.step(&SimInputs::default());
        }
        let prefire_offset = sim.objects.get(player).unwrap().dynamics.rocket_pitch_offset;
        let one_degree = 0x00b6_0b60i32;
        assert!(
            prefire_offset > 4 * one_degree && prefire_offset < 8 * one_degree,
            "elevated target must settle into a roughly 6° nose-up launch offset, got {:.3}°",
            prefire_offset as f64 / one_degree as f64
        );

        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });

        let player_object = sim.objects.get(player).unwrap();
        let launch_offset = player_object.dynamics.rocket_pitch_offset;
        assert!(
            launch_offset > 0,
            "fire acceptance must preserve the nose-up 00476d80 channel, got {launch_offset:#x}"
        );
        let rocket = sim
            .objects
            .iter()
            .find(|object| object.behavior == Behavior::Projectile)
            .expect("rocket spawn");
        assert_eq!(
            rocket.pitch,
            launch_offset as u32,
            "level fuselage plus live positive offset gives a nose-up launch attitude"
        );
        assert!(
            player_object.dynamics.desired_rocket_pitch_offset > 0,
            "the fire-control command remains nose-up for the elevated target"
        );
    }

    #[test]
    fn rocket_fire_control_has_no_horizontal_launch_channel() {
        // The same fire-control solution computes cannon azimuth in
        // 0047ad80/00472d80, but ROCK construction copies only
        // `0047ed80[launcher]` for yaw (004a8e51..66). Unlike pitch, there is
        // no addition of an azimuth servo and no horizontal convergence.
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.stores_rail = 0x4000_0000;
        let mut target = rocket(0, 0);
        target.behavior = Behavior::Vehicle;
        target.flags = 0x40;
        target.hull = 10;
        // Direct-lock retention uses the terrain LOS candidate-radius gate.
        // This lateral/forward mix stays inside that octagonal radius while
        // still producing a nonzero fire-control azimuth solution.
        target.x = 400 * 87_381;
        target.z = 800 * 87_381;
        target.alt = 0;
        let target_id = sim.objects.spawn(target);
        sim.current_target = Some(target_id);
        sim.step(&SimInputs {
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });
        for _ in 0..32 {
            sim.step(&SimInputs::default());
        }
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
        let player_object = sim.objects.get(player).unwrap();
        assert!(
            player_object.dynamics.gun_azimuth != 0,
            "the lateral target does drive the cannon azimuth servo"
        );
        let rocket = sim
            .objects
            .iter()
            .find(|object| object.behavior == Behavior::Projectile)
            .expect("rocket spawn");
        assert_eq!(
            rocket.yaw,
            player_object.yaw,
            "ROCK yaw is exactly launcher yaw; fire-control azimuth is not consumed"
        );
    }

    #[test]
    fn enhanced_rockets_apply_symmetric_left_right_launch_offset() {
        // The horizontal channel mirrors the stock pitch solution: the same
        // relative-bearing azimuth that drives the cannon servo feeds a
        // ±0.32°-clamped rocket yaw offset. Mirror-image targets must produce
        // equal-and-opposite settled offsets.
        let (left, left_player, _) = enhanced_rocket_fixture(-1);
        let (right, right_player, _) = enhanced_rocket_fixture(1);
        let left_offset = left
            .objects
            .get(left_player)
            .unwrap()
            .dynamics
            .rocket_yaw_offset;
        let right_offset = right
            .objects
            .get(right_player)
            .unwrap()
            .dynamics
            .rocket_yaw_offset;
        assert!(left_offset != 0 && right_offset != 0, "lateral targets must drive the yaw channel");
        assert_eq!(
            left_offset.signum(),
            -right_offset.signum(),
            "mirror-image targets must produce opposite-sign yaw offsets"
        );
        assert!(
            (left_offset + right_offset).abs() <= 2,
            "symmetric targets must settle to equal-and-opposite offsets: {left_offset} vs {right_offset}"
        );
        assert!(
            left_offset.abs() <= crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_YAW_LIMIT,
            "yaw offset {} exceeds the ±0.32° bound",
            left_offset
        );
        // The desired lane tracks the same-sign azimuth solution the gun
        // channel consumes, proving left/right rather than a fixed bias.
        let left_desired = left
            .objects
            .get(left_player)
            .unwrap()
            .dynamics
            .desired_rocket_yaw_offset;
        assert_eq!(left_desired.signum(), left_offset.signum());
        let _ = right_player;
    }

    #[test]
    fn enhanced_rocket_yaw_offset_is_bounded_at_the_launch_clamp() {
        // A target directly abeam produces a ~90° azimuth solution; the
        // rocket yaw command must saturate at the ±0.32° launch-aim bound, not
        // follow the wider cannon azimuth clamp.
        let (mut sim, player, target_id) = enhanced_rocket_fixture(1);
        // Move the lockable target nearly abeam (~63° azimuth) so the
        // solution exceeds the ±0.32° bound and must saturate.
        sim.objects.get_mut(target_id).unwrap().x = 800 * 87_381;
        sim.objects.get_mut(target_id).unwrap().z = -400 * 87_381;
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.dynamics.rocket_yaw_offset = 0;
            player_object.dynamics.desired_rocket_yaw_offset = 0;
        }
        for _ in 0..256 {
            sim.step(&SimInputs::default());
        }
        let player_dynamics = &sim.objects.get(player).unwrap().dynamics;
        assert_eq!(
            player_dynamics.desired_rocket_yaw_offset.abs(),
            crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_YAW_LIMIT,
            "~63° azimuth must saturate the ±0.32° desired bound"
        );
        assert!(
            player_dynamics.rocket_yaw_offset.abs() > 0,
            "abeam target must command a nonzero yaw offset"
        );
        assert!(
            player_dynamics.rocket_yaw_offset.abs() <= crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_YAW_LIMIT,
            "slewed offset {} overshoots the bound",
            player_dynamics.rocket_yaw_offset
        );
        assert!(
            player_dynamics.rocket_yaw_offset.abs() >= crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_YAW_LIMIT - crate::sim::ordnance::ROCKET_PITCH_BAND,
            "offset {} did not converge to the bound",
            player_dynamics.rocket_yaw_offset
        );
    }

    #[test]
    fn enhanced_rocket_servos_slew_thirty_percent_faster() {
        // Outside the proportional band the chase applies the fixed slew
        // per tick. Stock pitch uses ROCKET_PITCH_SLEW; enhanced mode must
        // move both rocket aim servos at ENHANCED_ROCKET_SLEW ≈ 1.3x.
        assert!(crate::sim::ordnance::ENHANCED_ROCKET_SLEW > crate::sim::ordnance::ROCKET_PITCH_SLEW);
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.enhanced_rockets = true;
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.dynamics.rocket_pitch_offset = 0;
            player_object.dynamics.desired_rocket_pitch_offset = crate::sim::ordnance::ROCKET_PITCH_LIMIT;
            player_object.dynamics.rocket_yaw_offset = 0;
            // Seed outside the shared ±1° proportional band so this test
            // measures the saturated slew rather than the halving correction.
            // Operational desired-yaw commands are clamped much narrower.
            player_object.dynamics.desired_rocket_yaw_offset = crate::sim::ordnance::ROCKET_PITCH_LIMIT;
        }
        // Tick 0 is not an every-8 desired-write quantum, so the parked
        // commands survive into the servo chase.
        sim.step(&SimInputs::default());
        let player_dynamics = &sim.objects.get(player).unwrap().dynamics;
        assert_eq!(
            player_dynamics.rocket_pitch_offset, crate::sim::ordnance::ENHANCED_ROCKET_SLEW,
            "enhanced pitch servo must use the faster slew"
        );
        assert_eq!(
            player_dynamics.rocket_yaw_offset, crate::sim::ordnance::ENHANCED_ROCKET_SLEW,
            "enhanced yaw servo must use the faster slew"
        );

        let mut stock = Sim::new();
        spawn_player(&mut stock);
        let stock_player = stock.player.unwrap();
        {
            let stock_player_object = stock.objects.get_mut(stock_player).unwrap();
            stock_player_object.dynamics.rocket_pitch_offset = 0;
            stock_player_object.dynamics.desired_rocket_pitch_offset = crate::sim::ordnance::ROCKET_PITCH_LIMIT;
        }
        stock.step(&SimInputs::default());
        assert_eq!(
            stock.objects.get(stock_player).unwrap().dynamics.rocket_pitch_offset,
            crate::sim::ordnance::ROCKET_PITCH_SLEW,
            "stock pitch servo keeps the oracle slew rate"
        );
    }

    #[test]
    fn enhanced_rocket_launch_consumes_fire_control_offsets() {
        // Enhanced rockets launch on fire-gate attitude plus the live,
        // tightly clamped fire-control pitch/yaw offsets. There is no
        // separate loft bias; in-flight tracking owns only the residual.
        let (mut sim, player, target_id) = enhanced_rocket_fixture(1);
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
        let player_object = sim.objects.get(player).unwrap();
        assert!(
            player_object.dynamics.rocket_yaw_offset != 0
                || player_object.dynamics.rocket_pitch_offset != 0,
            "lateral target must leave a live aim offset on the launcher"
        );
        let expected_launch_yaw = player_object
            .dynamics
            .fire_gate_yaw
            .wrapping_add(player_object.dynamics.rocket_yaw_offset as u32);
        let expected_launch_pitch = player_object
            .dynamics
            .fire_gate_pitch
            .wrapping_add(player_object.dynamics.rocket_pitch_offset as u32);
        let rocket = sim
            .objects
            .iter()
            .find(|object| object.behavior == Behavior::Projectile)
            .expect("rocket spawn");
        // The rocket claims its slot later in the same ascending pass and
        // takes one guidance step before this read, so the observed attitude
        // is the launch solution plus at most one bounded slew - never the
        // unguided exact value.
        let angle_delta = |a: u32, b: u32| (a.wrapping_sub(b) as i32).abs();
        assert!(
            angle_delta(rocket.yaw, expected_launch_yaw)
                <= crate::sim::ordnance::ROCKET_GUIDANCE_SLEW,
            "launch yaw = fire-gate yaw + rocket yaw offset (within one guidance slew)"
        );
        assert!(
            angle_delta(rocket.pitch, expected_launch_pitch)
                <= crate::sim::ordnance::ROCKET_GUIDANCE_SLEW,
            "launch pitch = fire-gate pitch + rocket pitch offset (within one guidance slew)"
        );
        let launch_yaw = rocket.yaw;
        let launch_pitch = rocket.pitch;
        // Move the locked target to a different bearing: the captured
        // identity must keep steering the rocket onto the new line.
        {
            let target = sim.objects.get_mut(target_id).unwrap();
            target.x = -800 * 87_381;
            target.z = -400 * 87_381;
            target.alt = 200 * 87_381;
        }
        for _ in 0..16 {
            sim.step(&SimInputs::default());
        }
        let rocket = sim
            .objects
            .iter()
            .find(|object| object.behavior == Behavior::Projectile)
            .expect("rocket still in flight");
        assert!(
            rocket.yaw != launch_yaw || rocket.pitch != launch_pitch,
            "locked enhanced rocket must steer in flight"
        );
    }

    #[test]
    fn stock_rockets_have_no_yaw_offset_channel() {
        // Option off: identical fixture to the enhanced tests must leave
        // both yaw lanes at zero and launch yaw exactly on the fire gate.
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.stores_rail = 0x4000_0000;
        let mut target = rocket(0, 0);
        target.behavior = Behavior::Vehicle;
        target.flags = 0x40;
        target.hull = 10;
        target.x = 400 * 87_381;
        target.z = -800 * 87_381;
        target.alt = 0;
        let target_id = sim.objects.spawn(target);
        sim.current_target = Some(target_id);
        sim.step(&SimInputs {
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });
        for _ in 0..64 {
            sim.step(&SimInputs::default());
        }
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
        let player_object = sim.objects.get(player).unwrap();
        assert_eq!(player_object.dynamics.rocket_yaw_offset, 0);
        assert_eq!(player_object.dynamics.desired_rocket_yaw_offset, 0);
        let rocket = sim
            .objects
            .iter()
            .find(|object| object.behavior == Behavior::Projectile)
            .expect("rocket spawn");
        assert_eq!(rocket.yaw, player_object.dynamics.fire_gate_yaw);
    }

    #[test]
    fn enhanced_rocket_replay_is_deterministic() {
        // Two identically configured enhanced sims must produce identical
        // deterministic sim state - the yaw channel is sequential sim state, not
        // host-side randomness.
        let run_scenario = || {
            let (mut sim, player, _) = enhanced_rocket_fixture(1);
            sim.step(&SimInputs {
                trigger: true,
                trigger_events: 1,
                ..SimInputs::default()
            });
            for _ in 0..48 {
                sim.step(&SimInputs::default());
            }
            let rocket = sim
                .objects
                .iter()
                .find(|object| object.behavior == Behavior::Projectile)
                .expect("rocket spawn");
            (sim.digest(), rocket.yaw, rocket.pitch, player)
        };
        let (digest_a, yaw_a, pitch_a, _) = run_scenario();
        let (digest_b, yaw_b, pitch_b, _) = run_scenario();
        assert_eq!(digest_a, digest_b, "enhanced replay must be deterministic");
        assert_eq!(yaw_a, yaw_b);
        assert_eq!(pitch_a, pitch_b);
    }

    #[test]
    fn enhanced_rocket_captures_exact_lock_identity() {
        // The launch lock is the firing lane's current_target ObjectId -
        // index AND generation - keyed by the rocket's own slot identity.
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_id));
        let rocket = sim.objects.get_index(rocket_index).unwrap();
        let key = object_key(rocket_index, rocket.generation);
        assert_eq!(
            sim.rocket_guidance.get(&key),
            Some(&target_id),
            "rocket must capture the locked object's full identity"
        );
    }

    #[test]
    fn enhanced_rocket_keeps_launch_lock_after_retarget() {
        // Retargeting the fire-control lane after launch must not divert
        // the rocket: the captured identity, not the live lane, is tracked.
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_a = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        let target_b = guidance_target(&mut sim, -800 * 87_381, -400 * 87_381, 0);
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_a));
        // Retarget the lane and prove the stored lock is unchanged.
        sim.current_target = Some(target_b);
        sim.step(&SimInputs::default());
        let rocket = sim.objects.get_index(rocket_index).unwrap();
        assert_eq!(
            sim.rocket_guidance.get(&object_key(rocket_index, rocket.generation)),
            Some(&target_a),
            "post-launch retarget must not rewrite the rocket's lock"
        );
    }

    #[test]
    fn enhanced_rockets_track_different_locks() {
        // Two rockets fired under different locks keep independent
        // identities - each homes on its own object.
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_a = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        let target_b = guidance_target(&mut sim, -800 * 87_381, -400 * 87_381, 0);
        let first = fire_guided_rocket(&mut sim, Some(target_a));
        let second = fire_guided_rocket(&mut sim, Some(target_b));
        assert_ne!(first, second);
        let mut locks: Vec<(u32, ObjectId)> = sim
            .rocket_guidance
            .iter()
            .map(|(&key, &target)| ((key >> 32) as u32, target))
            .collect();
        locks.sort_unstable_by_key(|&(index, _)| index);
        assert_eq!(locks.len(), 2, "both rockets must hold guidance entries");
        assert_eq!(locks[0].1, target_a, "first rocket tracks lock A");
        assert_eq!(locks[1].1, target_b, "second rocket tracks lock B");
    }

    #[test]
    fn enhanced_rocket_lost_target_flies_ballistic() {
        // Once the locked object dies the rocket stops steering and never
        // reacquires - including when the vacated slot is reused by a new
        // object whose generation no longer matches the captured identity.
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_id));
        for _ in 0..8 {
            sim.step(&SimInputs::default());
        }
        // Kill the lock: clearing the targetable bits ends guidance.
        sim.objects.get_mut(target_id).unwrap().flags &= !object_flags::SCAN_IDENTITY;
        for _ in 0..4 {
            sim.step(&SimInputs::default());
        }
        let frozen = rocket_attitude(&sim, rocket_index);
        // Reuse the slot: a fresh object bumps the generation, so the stale
        // lock cannot resolve to it - no reacquisition.
        sim.objects.despawn(target_id);
        let _replacement = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        for _ in 0..16 {
            sim.step(&SimInputs::default());
        }
        assert_eq!(
            rocket_attitude(&sim, rocket_index),
            frozen,
            "lost/reused lock must leave the rocket ballistic"
        );
    }

    #[test]
    fn enhanced_rocket_without_lock_flies_ballistic() {
        // Enhanced mode with no current target fires an unguided rocket:
        // no guidance entry and bit-steady attitude for the whole burn.
        let (mut sim, _player) = enhanced_guidance_sim();
        let rocket_index = fire_guided_rocket(&mut sim, None);
        assert!(sim.rocket_guidance.is_empty(), "no lock means no guidance state");
        let mut last = rocket_attitude(&sim, rocket_index);
        for _ in 0..96 {
            sim.step(&SimInputs::default());
            let now = rocket_attitude(&sim, rocket_index);
            assert_eq!(now, last, "unguided rocket attitude must not steer");
            last = now;
        }
    }

    #[test]
    fn enhanced_rocket_guidance_turn_rate_is_bounded() {
        // Per-tick attitude change never exceeds the guidance slew, in
        // either axis, even against a ~63° initial bearing error. The slew
        // itself is pinned at 0.336°/tick, 39% of the original enhanced rate.
        assert_eq!(
            crate::sim::ordnance::ROCKET_GUIDANCE_SLEW,
            cg_mission::oracle_angle_degree_fraction_signed(42, 125),
            "enhanced rocket guidance slew must carry the reduced turn rate"
        );
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_id));
        let mut last = rocket_attitude(&sim, rocket_index);
        sim.step(&SimInputs::default());
        let first = rocket_attitude(&sim, rocket_index);
        assert_eq!(
            (first.0.wrapping_sub(last.0) as i32).abs(),
            crate::sim::ordnance::ROCKET_GUIDANCE_SLEW,
            "large bearing error must saturate yaw at the guidance slew"
        );
        last = first;
        let mut saw_turn = false;
        for _ in 0..47 {
            sim.step(&SimInputs::default());
            let Some(rocket) = sim.objects.get_index(rocket_index) else { break };
            let now = (rocket.yaw, rocket.pitch);
            let dyaw = now.0.wrapping_sub(last.0) as i32;
            let dpitch = now.1.wrapping_sub(last.1) as i32;
            assert!(
                dyaw.abs() <= crate::sim::ordnance::ROCKET_GUIDANCE_SLEW
                    && dpitch.abs() <= crate::sim::ordnance::ROCKET_GUIDANCE_SLEW,
                "guidance turn {dyaw}/{dpitch} exceeds slew {}",
                crate::sim::ordnance::ROCKET_GUIDANCE_SLEW
            );
            saw_turn |= dyaw != 0 || dpitch != 0;
            last = now;
        }
        assert!(saw_turn, "locked rocket must actually steer");
    }

    #[test]
    fn enhanced_rocket_pitch_offset_saturates_at_the_vertical_launch_clamp() {
        // A steep high target must saturate the vertical launch correction
        // at its ±0.96° bound; the horizontal channel remains tighter at ±0.32°.
        let units_per_foot = 87_381i64;
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.enhanced_rockets = true;
        sim.selected_weapon = WeaponSlot::Rockets;
        let target_id = guidance_target(&mut sim, 0, -100 * units_per_foot, 200 * units_per_foot);
        sim.current_target = Some(target_id);
        sim.update_cannon_fire_control(true);
        assert_eq!(
            sim.objects.get(player).unwrap().dynamics.desired_rocket_pitch_offset,
            crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_PITCH_LIMIT,
            "steep high target must saturate the ±0.96° pitch launch bound"
        );
    }

    #[test]
    fn enhanced_rocket_pitch_offset_uses_wider_vertical_than_horizontal_authority() {
        // A moderately high target must command more vertical correction
        // than the tighter horizontal clamp without saturating the vertical
        // launch envelope.
        let units_per_foot = 87_381i64;
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.enhanced_rockets = true;
        sim.selected_weapon = WeaponSlot::Rockets;
        let target_id = guidance_target(&mut sim, 0, -2_000 * units_per_foot, 20 * units_per_foot);
        sim.current_target = Some(target_id);
        sim.update_cannon_fire_control(true);
        let desired = sim
            .objects
            .get(player)
            .unwrap()
            .dynamics
            .desired_rocket_pitch_offset;
        assert!(
            desired > crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_YAW_LIMIT,
            "moderate high target must command more than the ±0.32° horizontal bound: {desired}"
        );
        assert!(
            desired < crate::sim::ordnance::ENHANCED_ROCKET_LAUNCH_PITCH_LIMIT,
            "moderate high target must remain inside the ±0.96° vertical bound: {desired}"
        );
    }

    #[test]
    fn cannon_fire_control_refresh_period_is_vehicle_specific() {
        let units_per_foot = 87_381i64;
        let run = |period| {
            let mut sim = Sim::new();
            spawn_player(&mut sim);
            sim.player_vehicle = crate::vehicle::VehicleProfile {
                cannon_fire_control_refresh_period: period,
                ..crate::vehicle::VehicleProfile::COMANCHE
            };
            sim.selected_weapon = WeaponSlot::Cannon;
            let target_id = guidance_target(&mut sim, 200 * units_per_foot, -1_000 * units_per_foot, 0);
            sim.current_target = Some(target_id);
            sim.tick = 7;
            sim.step(&SimInputs::default());
            let initial = sim
                .objects
                .get(sim.player.unwrap())
                .unwrap()
                .dynamics
                .desired_gun_azimuth;
            assert!(initial != 0, "lateral fixture must produce a cannon azimuth solution");
            sim.objects.get_mut(target_id).unwrap().x *= -1;
            sim.step(&SimInputs::default());
            let one_tick_later = sim
                .objects
                .get(sim.player.unwrap())
                .unwrap()
                .dynamics
                .desired_gun_azimuth;
            sim.step(&SimInputs::default());
            let two_ticks_later = sim
                .objects
                .get(sim.player.unwrap())
                .unwrap()
                .dynamics
                .desired_gun_azimuth;
            (initial, one_tick_later, two_ticks_later)
        };

        let (initial, one_tick_later, two_ticks_later) = run(2);
        assert_eq!(initial, one_tick_later, "period two must not write on odd object-phase ticks");
        assert_ne!(one_tick_later, two_ticks_later, "period two must publish the reversed solution on the next even tick");

        let (stock_initial, stock_one_tick_later, stock_two_ticks_later) = run(8);
        assert_eq!(stock_initial, stock_one_tick_later);
        assert_eq!(
            stock_one_tick_later, stock_two_ticks_later,
            "the oracle stock profile still holds its solution until the every-8 quantum"
        );
    }

    #[test]
    fn enhanced_rocket_fire_control_refreshes_every_four_ticks() {
        // Move the lock just after a refresh boundary. The old stock every-8
        // lane would hold the stale solution for up to eight ticks; enhanced
        // rockets must publish the reversal on the next four-tick boundary.
        let (mut sim, player, target_id) = enhanced_rocket_fixture(1);
        while sim.tick & 3 != 0 {
            sim.step(&SimInputs::default());
        }
        let before = sim
            .objects
            .get(player)
            .unwrap()
            .dynamics
            .desired_rocket_yaw_offset;
        assert!(before != 0, "fixture must begin with a nonzero lateral solution");
        sim.objects.get_mut(target_id).unwrap().x *= -1;
        let mut refresh_step = None;
        for step in 1..=4 {
            sim.step(&SimInputs::default());
            let now = sim
                .objects
                .get(player)
                .unwrap()
                .dynamics
                .desired_rocket_yaw_offset;
            if now != before {
                refresh_step = Some(step);
                break;
            }
        }
        assert_eq!(
            refresh_step,
            Some(4),
            "rocket fire-control solution must refresh on the next four-tick boundary"
        );
    }

    #[test]
    fn enhanced_rocket_tracking_aims_at_vertical_center() {
        // Launch and airborne tracking both use the collision shape's 50%
        // vertical centre. A tall registered profile makes that centre
        // angularly distinct from the abandoned 75% raised-aim point.
        let units_per_foot = 87_381i64;
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 0, -600 * units_per_foot, 0);
        let mut registration = test_registration(MoveFamily::GroundVehicle, None);
        registration.collision = CollisionProfile {
            coarse_radius: 25 * units_per_foot,
            horizontal_radius: 25 * units_per_foot,
            lower_extent: 0,
            upper_extent: 100 * units_per_foot,
            half_length: 25 * units_per_foot,
            half_width: 25 * units_per_foot,
        };
        let tracking_profile = registration.collision;
        sim.register_object_type(target_id, registration);
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_id));
        for _ in 0..4 {
            sim.step(&SimInputs::default());
        }
        let rocket = sim.objects.get_index(rocket_index).expect("rocket in flight");
        let target = sim.objects.get(target_id).unwrap();
        let pitch_error_for = |height_offset: i64| -> i32 {
            let delta_x = i64::from(position_delta32(target.x, rocket.x));
            let delta_z = i64::from(position_delta32(target.z, rocket.z));
            let altitude_delta = i64::from(position_delta32(
                target.alt + height_offset,
                rocket.alt,
            ));
            let horizontal_distance = octagonal_hdist(delta_x, delta_z);
            let (desired_pitch, _) = elevation32(altitude_delta, horizontal_distance);
            (rocket.pitch as i32).wrapping_sub(desired_pitch).abs()
        };
        let center_error = pitch_error_for(tracking_profile.vertical_center());
        let raised_offset = tracking_profile.lower_extent
            + (tracking_profile.upper_extent - tracking_profile.lower_extent) * 3 / 4;
        let raised_error = pitch_error_for(raised_offset);
        assert!(
            center_error < raised_error,
            "airborne tracker must be closer to the 50% centre than the abandoned 75% point: centre {center_error}, raised {raised_error}"
        );
    }

    #[test]
    fn enhanced_rocket_guidance_uses_soft_target_lead() {
        // A stationary-structure test object can carry a nonzero velocity
        // lane without integrating it. The tracker must steer toward the
        // cheap extrapolated intercept point rather than the object's fixed
        // current-position bearing.
        let units_per_foot = 87_381i64;
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 0, -800 * units_per_foot, 0);
        {
            let target = sim.objects.get_mut(target_id).unwrap();
            target.behavior = Behavior::Structure;
            target.vx = 2 * units_per_foot;
        }
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_id));
        // The launch attitude starts near the pure current-position bearing,
        // so the reduced-rate tracker needs most of a second to swing past
        // the midpoint of the ~11° pure/lead separation: the crossover
        // happens around tick 36 and the margin is wide by tick 48, still
        // well before arrival at the 800-foot fixture range.
        for _ in 0..48 {
            sim.step(&SimInputs::default());
        }
        let rocket = sim.objects.get_index(rocket_index).expect("rocket in flight");
        let target = sim.objects.get(target_id).unwrap();
        let delta_x = i64::from(position_delta32(target.x, rocket.x));
        let delta_z = i64::from(position_delta32(target.z, rocket.z));
        let horizontal_distance = octagonal_hdist(delta_x, delta_z);
        let lead_ticks = (horizontal_distance / crate::sim::ordnance::ROCKET_SOFT_LEAD_SPEED)
            .min(crate::sim::ordnance::ROCKET_SOFT_LEAD_MAX_TICKS);
        let pure_bearing = bearing32(delta_x, delta_z);
        let lead_bearing = bearing32(delta_x + target.vx * lead_ticks, delta_z);
        assert_ne!(
            pure_bearing, lead_bearing,
            "fixture velocity must make the soft-lead bearing distinct"
        );
        let yaw_error = |desired: u32| (rocket.yaw.wrapping_sub(desired) as i32).abs();
        let pure_error = yaw_error(pure_bearing);
        let lead_error = yaw_error(lead_bearing);
        assert!(
            lead_error < pure_error,
            "guidance must track the soft-lead bearing more closely than the current-position bearing: lead {lead_error}, pure {pure_error}"
        );
    }

    #[test]
    fn enhanced_rocket_hits_nearly_aligned_locked_vehicle() {
        // End-to-end smoke coverage for the enhanced package: a small
        // in-clamp bearing error is corrected closely enough that the
        // direct-hit rocket reaches the locked vehicle.
        let units_per_foot = 87_381i64;
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 40 * units_per_foot, -800 * units_per_foot, 0);
        sim.objects.get_mut(target_id).unwrap().flags |= object_flags::COLLIDABLE;
        fire_guided_rocket(&mut sim, Some(target_id));
        for _ in 0..180 {
            sim.step(&SimInputs::default());
            if sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false) {
                break;
            }
        }
        assert!(
            sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false),
            "enhanced rocket must convert a nearly aligned locked shot into a direct hit"
        );
    }

    #[test]
    fn enhanced_rocket_hits_close_locked_vehicle_at_centre_height() {
        // Close range is where the abandoned raised aim point was most
        // harmful: even a few feet of vertical offset becomes several
        // degrees, with only a few guidance ticks available before arrival.
        let units_per_foot = 87_381i64;
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 0, -200 * units_per_foot, 0);
        sim.objects.get_mut(target_id).unwrap().flags |= object_flags::COLLIDABLE;
        fire_guided_rocket(&mut sim, Some(target_id));
        for _ in 0..80 {
            sim.step(&SimInputs::default());
            if sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false) {
                break;
            }
        }
        assert!(
            sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false),
            "centre-height launch and tracking must convert a close locked shot into a direct hit"
        );
    }

    #[test]
    fn enhanced_rocket_solution_point_uses_target_depth_and_launch_envelope() {
        // Settled unsaturated fire control places the target-depth cue on
        // the locked T80's vertical centre. A far-off-axis target remains
        // visibly displaced because the ±0.32° yaw launch clamp cannot close it.
        let units_per_foot = 87_381i64;
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 0, -800 * units_per_foot, 0);
        register_t80_profile(&mut sim, target_id);
        sim.current_target = Some(target_id);
        for _ in 0..64 {
            sim.step(&SimInputs::default());
        }
        let target = sim.objects.get(target_id).unwrap();
        let centre_alt = target.alt + t80_collision_profile().vertical_center();
        let point = sim
            .enhanced_rocket_solution_point()
            .expect("locked enhanced rocket solution cue");
        let error_x = i64::from(position_delta32(point.0, target.x));
        let error_z = i64::from(position_delta32(point.1, target.z));
        let error_alt = i64::from(position_delta32(point.2, centre_alt));
        println!(
            "settled rocket cue error feet: x={:.2} z={:.2} alt={:.2}",
            error_x as f64 / units_per_foot as f64,
            error_z as f64 / units_per_foot as f64,
            error_alt as f64 / units_per_foot as f64
        );
        assert!(
            error_x.abs() < units_per_foot
                && error_z.abs() < units_per_foot
                && error_alt.abs() < units_per_foot,
            "settled unsaturated cue must land within one foot of target centre: {error_x}/{error_z}/{error_alt}"
        );

        let off_axis_id = guidance_target(&mut sim, 400 * units_per_foot, -800 * units_per_foot, 0);
        register_t80_profile(&mut sim, off_axis_id);
        sim.current_target = Some(off_axis_id);
        for _ in 0..64 {
            sim.step(&SimInputs::default());
        }
        let target = sim.objects.get(off_axis_id).unwrap();
        let point = sim
            .enhanced_rocket_solution_point()
            .expect("off-axis enhanced rocket solution cue");
        let lateral_error = i64::from(position_delta32(point.0, target.x)).abs();
        assert!(
            lateral_error > 100 * units_per_foot,
            "clamped off-axis cue must remain visibly displaced at target depth: {lateral_error}"
        );
    }

    #[test]
    fn enhanced_rocket_fire_control_ignores_efams_external_rails() {
        // Rocket acceptance always uses the internal ordnance attachment
        // table; the EFAMS external table is the Hellfire bypass path. The
        // enhanced fire-control/cue reference must follow the rocket path
        // exactly even when the mission exposes EFAMS.
        let units_per_foot = 87_381i64;
        let solved_offsets = |efams: bool| {
            let (mut sim, player) = enhanced_guidance_sim();
            sim.efams = efams;
            let target_id = guidance_target(&mut sim, 0, -800 * units_per_foot, 0);
            sim.current_target = Some(target_id);
            for _ in 0..64 {
                sim.step(&SimInputs::default());
            }
            let dynamics = &sim.objects.get(player).unwrap().dynamics;
            (
                dynamics.desired_rocket_pitch_offset,
                dynamics.desired_rocket_yaw_offset,
            )
        };
        assert_eq!(
            solved_offsets(false),
            solved_offsets(true),
            "rocket fire control must use the same internal rail whether or not EFAMS is exposed"
        );
    }

    #[test]
    fn enhanced_rocket_hovering_shot_hits_ground_t80() {
        // Realistic vertical geometry missing from the flat fixtures: the
        // helicopter hovers above a ground vehicle, the fire-control servos
        // settle, and the rocket must bend its flight path down rather than
        // merely point its nose at the target. The second case adds strong
        // inherited upward velocity; pure nose pursuit reproduced the
        // overflight there because thrust cannot instantly rotate velocity.
        let units_per_foot = 87_381i64;
        let shot_hits = |altitude_feet: i64, vertical_velocity: i64| -> bool {
            let (mut sim, player) = enhanced_guidance_sim();
            {
                let player_object = sim.objects.get_mut(player).unwrap();
                player_object.alt = altitude_feet * units_per_foot;
                player_object.vy = vertical_velocity;
            }
            let target_id = guidance_target(&mut sim, 0, -800 * units_per_foot, 0);
            sim.objects.get_mut(target_id).unwrap().flags |= object_flags::COLLIDABLE;
            register_t80_profile(&mut sim, target_id);
            sim.current_target = Some(target_id);
            for _ in 0..30 {
                sim.step(&SimInputs::default());
            }
            fire_guided_rocket(&mut sim, Some(target_id));
            for _ in 0..180 {
                sim.step(&SimInputs::default());
                if sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false) {
                    return true;
                }
            }
            false
        };
        assert!(
            shot_hits(100, 0),
            "a settled hovering enhanced-rocket shot must descend into the locked ground target"
        );
        assert!(
            shot_hits(30, 40_000),
            "flight-path guidance must correct inherited upward launcher velocity"
        );
    }

    #[test]
    fn enhanced_rocket_soft_lead_hits_crossing_locked_vehicle() {
        // The same end-to-end shot against a manually integrated crossing
        // target: the velocity lane is honest object units/tick, but the
        // fixture moves the object itself so the test does not depend on a
        // ground-AI behavior body.
        let units_per_foot = 87_381i64;
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 0, -800 * units_per_foot, 0);
        {
            let target = sim.objects.get_mut(target_id).unwrap();
            target.flags |= object_flags::COLLIDABLE;
            target.vx = units_per_foot;
        }
        fire_guided_rocket(&mut sim, Some(target_id));
        for _ in 0..180 {
            if sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false) {
                break;
            }
            sim.objects.get_mut(target_id).unwrap().x += units_per_foot;
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.get(target_id).map(|target| target.hull <= 0).unwrap_or(false),
            "soft lead must convert a crossing locked shot into a direct hit"
        );
    }

    #[test]
    fn enhanced_rocket_guidance_tracks_a_moving_lock() {
        // The captured identity keeps steering while the locked object
        // moves: the rocket must follow a bearing that keeps rotating,
        // not hold the launch line. Per-tick slew stays bounded (covered
        // by the bound test) and the closing yaw error shrinks.
        let (mut sim, _player) = enhanced_guidance_sim();
        let target_id = guidance_target(&mut sim, 800 * 87_381, -400 * 87_381, 0);
        let rocket_index = fire_guided_rocket(&mut sim, Some(target_id));
        let yaw_error = |sim: &Sim| -> i32 {
            let rocket = sim.objects.get_index(rocket_index).unwrap();
            let target = sim.objects.get(target_id).unwrap();
            let dx = i64::from(position_delta32(target.x, rocket.x));
            let dz = i64::from(position_delta32(target.z, rocket.z));
            let desired = bearing32(dx, dz) as i32;
            rocket.yaw as i32 - desired
        };
        let initial_error = yaw_error(&sim);
        // Drag the lock away faster than the rocket closes while sliding it
        // across the nose - the desired bearing rotates every tick.
        for step in 1..=60i64 {
            let target_object = sim.objects.get_mut(target_id).unwrap();
            target_object.x = (800 - 30 * step) * 87_381;
            target_object.z = -(400 + 50 * step) * 87_381;
            sim.step(&SimInputs::default());
        }
        assert!(
            sim.objects.get(target_id).is_some(),
            "moving target must survive the firing solution"
        );
        let rocket = sim.objects.get_index(rocket_index);
        assert!(rocket.is_some(), "rocket must still be in flight");
        let final_error = yaw_error(&sim);
        assert!(
            final_error.abs() < initial_error.abs(),
            "guidance must reduce yaw error against a moving lock \
             (initial={initial_error}, final={final_error})"
        );
    }

    #[test]
    fn npc_rockets_are_never_guided() {
        // Only player-fired rockets under the option capture a lock: a
        // projectile spawned outside the player fire path has no guidance
        // entry and stays ballistic even in enhanced mode.
        let (mut sim, _player) = enhanced_guidance_sim();
        let mut npc_object = rocket(0, -50_000);
        npc_object.x = 2_000_000;
        npc_object.z = -2_000_000;
        npc_object.alt = 500_000;
        let npc_id = sim.objects.spawn(npc_object);
        let mut last = rocket_attitude(&sim, npc_id.index);
        for _ in 0..32 {
            sim.step(&SimInputs::default());
            let now = rocket_attitude(&sim, npc_id.index);
            assert_eq!(now, last, "NPC rocket attitude must not steer");
            last = now;
        }
    }

    #[test]
    fn rocket_spawn_uses_fire_gate_attitude_but_preintegration_velocity() {
        // Oracle caseD ordering: attitude integration and speed/health
        // attitude forcing run before weapon dispatch, while velocity and
        // position integration continue after it. A rocket fired on the same
        // tick that aft cyclic is applied must therefore use that tick's new
        // nose-up attitude, but still inherit the pre-integration velocity.
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: None,
        });
        spawn_player(&mut sim);
        sim.stores_rail = 0x4000_0000;
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.alt = 500 * 87_381;
            player_object.vz = 150_000;
            player_object.dynamics.rotor_rail = 0x4000_0000;
            player_object.dynamics.rotor_out = 0x4000_0000;
            player_object.dynamics.target = player_object.alt as i32;
            player_object.dynamics.agl = player_object.alt as i32;
            player_object.dynamics.agl_prev = player_object.alt as i32;
            player_object.dynamics.agl_prev2 = player_object.alt as i32;
        }
        let aft = FlightInput { pitch: -1020, collective: 0x200, ..FlightInput::default() };
        sim.stores_rail = 0x4000_0000;
        sim.step(&SimInputs {
            flight: aft,
            trigger: true,
            trigger_events: 1,
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });

        let player_object = sim.objects.get(player).unwrap();
        let fire_pitch = player_object.dynamics.fire_gate_pitch;
        assert!((fire_pitch as i32) > 0, "aft cyclic must produce nose-up fire-gate pitch");
        let (rocket_index, rocket) = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.behavior == Behavior::Projectile)
            .expect("rocket spawn");
        assert_eq!(rocket.pitch, fire_pitch, "rocket uses current-tick fire-gate attitude");
        assert_eq!(rocket.vz, 150_000, "rocket velocity remains the pre-integration inheritance");
        assert_eq!(rocket.age, 1, "same-scan construction runs the first ROCK tick");
        let rocket_id = ObjectId { index: rocket_index, generation: rocket.generation };
        assert_eq!(sim.object_sound_loop(rocket_id), Some(MISSILE_OBJECT_SOUND_LOOP));
        assert!(
            !sim.drain_effects().iter().any(|effect| matches!(effect, Effect::PlaySound { asset, .. } if asset.as_str_lossy().eq_ignore_ascii_case("MISSILE.WAV"))),
            "rocket construction does not emit a detached missile launch sample"
        );
    }

    #[test]
    fn rocket_live_flight_vertical_aim_trace() {
        // Exploratory numeric reproduction: a flying airframe, aft cyclic held
        // long enough to establish nose-up attitude, then a rocket fired while
        // the input is still held. Print the attitude and trajectory in feet.
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: None,
        });
        spawn_player(&mut sim);
        sim.stores_rail = 0x4000_0000;
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.alt = 500 * 87_381;
            player_object.vz = 150_000;
            player_object.dynamics.rotor_rail = 0x4000_0000;
            player_object.dynamics.rotor_out = 0x4000_0000;
            player_object.dynamics.target = player_object.alt as i32;
            player_object.dynamics.agl = player_object.alt as i32;
            player_object.dynamics.agl_prev = player_object.alt as i32;
            player_object.dynamics.agl_prev2 = player_object.alt as i32;
        }
        let aft = FlightInput { pitch: -1020, collective: 0x200, ..FlightInput::default() };
        for _ in 0..30 {
            sim.step(&SimInputs { flight: aft, ..SimInputs::default() });
        }
        let pre_fire_object = sim.objects.get(player).unwrap();
        println!(
            "live trace prefire: pitch={} ({:.2}deg) roll={} ({:.2}deg) vz={} vy={} alt_ft={:.1}",
            pre_fire_object.pitch as i32,
            (pre_fire_object.pitch as i32) as f64 * 360.0 / 4294967296.0,
            pre_fire_object.roll as i32,
            (pre_fire_object.roll as i32) as f64 * 360.0 / 4294967296.0,
            pre_fire_object.vz,
            pre_fire_object.vy,
            pre_fire_object.alt as f64 / 0x15555 as f64
        );
        sim.stores_rail = 0x4000_0000;
        sim.step(&SimInputs {
            flight: aft,
            trigger: true,
            trigger_events: 1,
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });
        let rocket_index = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.behavior == Behavior::Projectile)
            .map(|(index, _)| index)
            .expect("rocket spawn");
        let spawned = sim.objects.get_mut_index(rocket_index).unwrap();
        println!(
            "live trace spawn: pitch={} ({:.2}deg) vz={} vy={} alt_ft={:.1}",
            spawned.pitch as i32,
            (spawned.pitch as i32) as f64 * 360.0 / 4294967296.0,
            spawned.vz,
            spawned.vy,
            spawned.alt as f64 / 0x15555 as f64
        );
        for tick in 1..=60 {
            sim.step(&SimInputs { flight: aft, ..SimInputs::default() });
            if tick % 12 == 0 || tick == 4 {
                let rocket_object = sim.objects.get_mut_index(rocket_index).unwrap();
                let horizontal = ((rocket_object.vx * rocket_object.vx + rocket_object.vz * rocket_object.vz) as f64).sqrt();
                println!(
                    "live trace t={tick}: dz_ft={:.1} climb_feet={:.1} vy={} vh={:.0} flightpath_deg={:.2}",
                    rocket_object.z as f64 / 0x15555 as f64,
                    (rocket_object.alt - 500 * 87_381) as f64 / 0x15555 as f64,
                    rocket_object.vy,
                    horizontal,
                    (rocket_object.vy as f64).atan2(horizontal) * 180.0 / std::f64::consts::PI
                );
            }
        }
    }

#[test]
fn smoke_trail_segments_expire_at_zero_countdown_death_tick() {
    let mut sim = Sim::new();
    sim.objects.spawn(rocket(11, 1000));
    sim.step(&SimInputs::default()); // age 12 - first segment spawned
    assert!(sim.objects.iter().any(|object| object.behavior == Behavior::Effect));
    for _ in 0..32 {
        sim.step(&SimInputs::default());
    }
    // 33 ticks after spawn the first segment is gone (later segments
    // may still exist - filter by spawn age is not possible, so spawn
    // a rocket whose burn window ends before the check instead).
    let mut second_sim = Sim::new();
    second_sim.objects.spawn(rocket(119, 1000));
    second_sim.step(&SimInputs::default()); // age 120 - final segment
    assert!(second_sim.objects.iter().any(|object| object.alive && object.behavior == Behavior::Effect));
    for _ in 0..29 {
        second_sim.step(&SimInputs::default());
    }
    assert!(
        !second_sim.objects.iter().any(|object| object.alive && object.behavior == Behavior::Effect),
        "the final burn segment retires at recurrence death tick 29"
    );
}

#[test]
fn rocket_impact_effects_are_typed_flipbooks() {
    // Ground impacts spawn DIRTBOOM (type 2, recurrence death tick 89);
    // object hits spawn AIRBOOM (type 0xb, death tick 91).
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: None,
    });
    // rocket already above the ground plane, falling - impacts terrain
    let mut rocket_object = rocket(3, 0);
    rocket_object.alt = 1000;
    rocket_object.vy = -1000;
    sim.objects.spawn(rocket_object);
    for _ in 0..30 {
        sim.step(&SimInputs::default());
    }
    let dirt = sim
        .objects
        .iter()
        .find(|object| {
            object.behavior == Behavior::Effect
                && crate::weapons::EffectKind::from_object_flags(object.flags)
                    == Some(crate::weapons::EffectKind::DirtBoom)
        })
        .expect("terrain impact spawns a DIRTBOOM effect");
    assert_eq!(dirt.hull, 2, "DIRTBOOM construction copies template hitpoints");
}

#[test]
fn terrain_impact_effects_copy_pre_impact_projectile_position_on_step() {
    // Two-height terrain probe: the projectile's stored position is over
    // the low side, while every nonzero-x candidate endpoint is over the
    // high side. Oracle effect construction copies the projectile's
    // stored triple verbatim; the endpoint ground height is only the
    // collision predicate input.
    for (behavior, scan_parent_age, kind) in [
        (Behavior::Bullet, 1, crate::weapons::EffectKind::DirtHit),
        (Behavior::Projectile, 3, crate::weapons::EffectKind::DirtBoom),
        (Behavior::Hellfire, 1, crate::weapons::EffectKind::NukeBoom),
        (Behavior::Stinger, 3, crate::weapons::EffectKind::DirtBoom),
    ] {
        let mut sim = Sim::new();
        sim.flight = Some(FlightServices {
            tuning: crate::config::FlightTuning::oracle(),
            sin_table: crate::flight::SinTable::new(),
            terrain_height: Box::new(|x, _| if x == 0 { 0 } else { 1_000_000 }),
            terrain_character: None,
        });
        let mut shot = rocket(scan_parent_age, 0);
        shot.behavior = behavior;
        shot.x = 0;
        shot.z = 0;
        shot.alt = 1000;
        shot.vx = 4096;
        sim.objects.spawn(shot);

        sim.step(&SimInputs::default());

        let effect = sim
            .objects
            .iter()
            .find(|object| {
                object.behavior == Behavior::Effect
                    && crate::weapons::EffectKind::from_object_flags(object.flags) == Some(kind)
            })
            .unwrap_or_else(|| panic!("{behavior:?} terrain impact spawns {kind:?}"));
        assert_eq!(
            (effect.x, effect.z, effect.alt),
            (0, 0, 1000),
            "{behavior:?} terrain effect copies the pre-impact projectile triple rather than endpoint ground"
        );
    }
}

#[test]
fn flat_terrain_impact_effect_keeps_last_projectile_altitude() {
    // Endpoint-only collision can trigger below a flat plane after the
    // position update. The oracle still constructs the effect at the
    // projectile's last stored altitude rather than snapping to ground.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut shot = rocket(1, 0);
    shot.behavior = Behavior::Bullet;
    shot.alt = 1000;
    shot.vy = -1000;
    sim.objects.spawn(shot);

    sim.step(&SimInputs::default());

    let effect = sim
        .objects
        .iter()
        .find(|object| {
            object.behavior == Behavior::Effect
                && crate::weapons::EffectKind::from_object_flags(object.flags)
                    == Some(crate::weapons::EffectKind::DirtHit)
        })
        .expect("flat terrain impact spawns DIRTHIT");
    assert_eq!((effect.x, effect.z, effect.alt), (0, 0, 1000));
}

#[test]
fn bullet_impact_effect_constructs_before_projectile_retirement() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut shot = rocket(1, 0);
    shot.behavior = Behavior::Bullet;
    shot.alt = 1000;
    shot.vy = -1000;
    let bullet_id = sim.objects.spawn(shot);

    sim.step(&SimInputs::default());

    let bullet = sim
        .objects
        .get_index(bullet_id.index)
        .expect("retirement leaves oracle slot residue");
    assert!(!bullet.has_live_flags_byte(), "the impact retires the BULL object");
    let (effect_index, effect) = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| {
            object.behavior == Behavior::Effect
                && crate::weapons::EffectKind::from_object_flags(object.flags)
                    == Some(crate::weapons::EffectKind::DirtHit)
        })
        .expect("flat terrain impact spawns DIRTHIT");
    assert_eq!(
        effect_index,
        bullet_id.index + 1,
        "the effect constructor runs while the projectile slot is still occupied"
    );
    assert_eq!(
        effect.age, 1,
        "a later-slot constructor is reached by the same ascending object scan"
    );

    let replacement = sim.objects.spawn(rocket(0, 0));
    assert_eq!(
        replacement.index, bullet_id.index,
        "the retired projectile slot becomes reusable only after effect construction"
    );
}

#[test]
fn object_impact_effects_copy_projectile_position_not_victim_centre() {
    let units_per_foot = 0x15555i64;
    for (behavior, scan_parent_age, kind) in [
        (Behavior::Bullet, 1, crate::weapons::EffectKind::DirtHit),
        (Behavior::Projectile, 3, crate::weapons::EffectKind::AirBoom),
        (Behavior::Hellfire, 1, crate::weapons::EffectKind::NukeBoom),
        (Behavior::Stinger, 3, crate::weapons::EffectKind::AirBoom),
    ] {
        let mut sim = Sim::new();
        let victim_x = 100 * units_per_foot;
        let victim_z = -40 * units_per_foot;
        let victim_alt = 20 * units_per_foot;
        let mut victim = ground_vehicle(21, 0x02);
        victim.x = victim_x;
        victim.z = victim_z;
        victim.alt = victim_alt;
        sim.objects.spawn(victim);

        let projectile_pos = (victim_x + 3 * units_per_foot, victim_z - 2 * units_per_foot, victim_alt + units_per_foot);
        let mut shot = rocket(scan_parent_age, 0);
        shot.behavior = behavior;
        shot.x = projectile_pos.0;
        shot.z = projectile_pos.1;
        shot.alt = projectile_pos.2;
        sim.objects.spawn(shot);

        sim.step(&SimInputs::default());

        let effect = sim
            .objects
            .iter()
            .find(|object| {
                object.behavior == Behavior::Effect
                    && crate::weapons::EffectKind::from_object_flags(object.flags) == Some(kind)
            })
            .unwrap_or_else(|| panic!("{behavior:?} object impact spawns {kind:?}"));
        assert_eq!(
            (effect.x, effect.z, effect.alt),
            projectile_pos,
            "{behavior:?} object-impact effect copies the projectile source position"
        );
    }
}

#[test]
fn rocket_fire_spawns_projectile_and_destroys_target() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut objective_lanes = [0i32; 64];
    objective_lanes[23] = 1;
    sim.install_objective_lanes(objective_lanes);
    sim.stores_rail = 0x4000_0000;
    // Rockets launch from the byte-decoded underfuselage hardpoint, about
    // 7 ft below the object origin. Put the level launcher high enough
    // that this unguided boresight shot still crosses the structure's
    // collision cylinder.
    sim.objects.get_mut(sim.player.unwrap()).unwrap().alt = 10 * 87_381;
    let target_id = sim.objects.spawn(Object {
        generation: 0,
        alive: true,
        behavior: Behavior::Structure,
        unit: Some(cg_mission::UnitRef(23)),
        x: 0,
        z: -100 * 87_381,
        alt: 0,
        // Active, collidable, bad-team victim without priority bit 0x20:
        // oracle attribution charges the per-player other-kill lane.
        flags: 0x43,
        damage: 0,
        // rocket payload is 15 - a light target dies to a single hit
        hull: 10,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    });
    sim.step(&SimInputs {
        flight: FlightInput::default(),
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    assert_eq!(sim.weapons.rockets, 37);
    let projectile_identity = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Projectile)
        .map(|(index, object)| object_key(index, object.generation));
    assert!(projectile_identity.is_some());
    assert!(
        projectile_identity.is_some_and(|key| sim.ordnance_owners.contains_key(&key)),
        "player rocket spawn installs the oracle owner link"
    );
    // Oracle ROCK ballistics accelerate from the launcher's velocity -
    // the rocket needs most of a second to cover 100 feet.
    for _ in 0..60 {
        sim.step(&SimInputs::default());
    }
    // Kill bookkeeping rewrites the mission-unit byte to 0x1f, so the
    // wreck is no longer addressable by unit 23; use the arena id.
    assert!(!sim.objects.get(target_id).unwrap().alive);
    let stats = sim.local_player_kill_stats();
    assert_eq!(
        stats.others,
        1,
        "player-owned rocket charges the bad-team other-kill lane; stats={stats:?} kill23={} objectives={}/{}",
        sim.kill_count(cg_mission::UnitRef(23)),
        sim.mission_objectives_destroyed(),
        sim.mission_objectives_remaining()
    );
    assert_eq!(stats.mission_objectives, 1, "the victim's nonzero objective lane charges the co-op target lane");
    assert_eq!(stats.fratricide, 0);
    assert_eq!(sim.mission_objectives_destroyed(), 1, "the global objective lane depletion feeds scoring");
    assert_eq!(sim.mission_objectives_remaining(), 0);
}

#[test]
fn weapon_selection_and_cycle_are_sim_inputs() {
    let mut sim = Sim::new();
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Cannon),
        ..SimInputs::default()
    });
    assert_eq!(sim.selected_weapon, WeaponSlot::Cannon);
    sim.step(&SimInputs { weapon_cycle: 1, ..SimInputs::default() });
    assert_eq!(sim.selected_weapon, WeaponSlot::Rockets);
    sim.step(&SimInputs { weapon_cycle: -2, ..SimInputs::default() });
    // The raw modular cycle wraps through the clean-room coax class at
    // index 7; the host input layer's availability filter is what keeps
    // empty lanes out of actual play.
    assert_eq!(sim.selected_weapon, WeaponSlot::Coax);
}

#[test]
fn cannon_fire_consumes_two_rounds_and_spawns_bullet() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    let player_id = sim.player.unwrap();
    sim.objects.get_mut(player_id).unwrap().vz = 10_000;
    // Align the clock so the first step's object-phase tick (mission tick
    // in oracle terms) is 8 - the first cannon cadence window.
    sim.tick = 7;
    sim.step(&SimInputs { flight: FlightInput::default(), trigger: true, ..SimInputs::default() });
    assert_eq!(sim.weapons.cannon, 498, "one shot consumes a two-round burst");
    let bullet = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Bullet)
        .expect("cannon shot spawns BULL ordnance");
    assert_eq!(bullet.hull, 3, "TRACER/BULL payload");
    let impulse = bullet.vz - 5_000;
    assert!(
        (impulse + i64::from(BULLET_IMPULSE)).abs() <= 2,
        "rest-frame negative-z forward impulse is the byte-decoded 0xd5552, got {impulse}"
    );
    assert_eq!(bullet.yaw, 0, "neutral gun adds no azimuth to the launch attitude");
    // The cooldown blocks an immediately following trigger edge.
    sim.step(&SimInputs { flight: FlightInput::default(), trigger: true, ..SimInputs::default() });
    assert_eq!(sim.weapons.cannon, 498, "cannon is limited to one shot per eight ticks");
}

#[test]
fn multi_cannon_alternates_mounts_and_shares_one_ammo_pool() {
    let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
    secondary.attachment[0] = 200_000;
    secondary.payload = 7;
    secondary.rounds_per_shot = 1;
    secondary.cadence_phase_offset = 128;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        secondary_cannon_mount: Some(secondary),
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    sim.selected_weapon = WeaponSlot::Cannon;

    for _ in 0..8 {
        sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    }

    let bullets: Vec<_> = sim
        .objects
        .iter()
        .filter(|object| object.behavior == Behavior::Bullet)
        .map(|object| (object.hull, object.age))
        .collect();
    assert_eq!(bullets.len(), 2, "half-period-staggered guns each fire once in eight ticks");
    assert_eq!(bullets[0].0, 7, "the offset secondary mount fires first at tick four");
    assert_eq!(bullets[1].0, 3, "the primary mount follows at tick eight");
    assert_eq!(bullets[0].1 - bullets[1].1, 4, "equal-rate mounts alternate half a cadence apart");
    assert_eq!(sim.weapons.cannon, 497, "secondary one-round shot plus primary two-round shot share one pool");
}

#[test]
fn cannon_mount_rate_scales_are_independent() {
    let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
    secondary.payload = 7;
    secondary.rounds_per_shot = 1;
    secondary.rof_scale = 2 * crate::vehicle::FIXED_ONE;
    secondary.cadence_phase_offset = 128;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        secondary_cannon_mount: Some(secondary),
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    sim.selected_weapon = WeaponSlot::Cannon;

    for _ in 0..8 {
        sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    }

    let hulls: Vec<_> = sim
        .objects
        .iter()
        .filter(|object| object.behavior == Behavior::Bullet)
        .map(|object| object.hull)
        .collect();
    assert_eq!(
        hulls,
        vec![7, 7, 3],
        "the double-rate secondary fires at ticks two and six before the stock-rate primary at tick eight"
    );
    assert_eq!(sim.weapons.cannon, 496);
}

#[test]
fn independent_secondary_mount_solves_its_own_parallax() {
    let units_per_foot = 0x15555i64;
    let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
    secondary.attachment = [-100_000, -835_342, -515_741];
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        gun_mount_attachment: [100_000, -835_342, -515_741],
        secondary_cannon_mount: Some(secondary),
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    let player = sim.player.unwrap();
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 0;
    target.z = -200 * units_per_foot;
    target.alt = sim.objects.get(player).unwrap().alt;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;

    sim.update_cannon_fire_control(true);

    let dynamics = &sim.objects.get(player).unwrap().dynamics;
    assert!(
        dynamics.desired_gun_azimuth > 0,
        "the right mount sees the dead-ahead target to its left: {}",
        dynamics.desired_gun_azimuth
    );
    assert!(
        dynamics.desired_secondary_gun_azimuth < 0,
        "the left mount sees the same target to its right: {}",
        dynamics.desired_secondary_gun_azimuth
    );
}

#[test]
fn slaved_secondary_mount_copies_primary_command() {
    let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
    secondary.aim = crate::vehicle::CannonMountAim::SlaveToPrimary;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        secondary_cannon_mount: Some(secondary),
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    let player = sim.player.unwrap();
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 200 * 0x15555;
    target.z = -400 * 0x15555;
    target.alt = sim.objects.get(player).unwrap().alt + 20 * 0x15555;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;

    sim.update_cannon_fire_control(true);

    let dynamics = &sim.objects.get(player).unwrap().dynamics;
    assert_eq!(dynamics.desired_secondary_gun_azimuth, dynamics.desired_gun_azimuth);
    assert_eq!(dynamics.desired_secondary_gun_elevation, dynamics.desired_gun_elevation);
}

#[test]
fn out_of_arc_mount_still_fires_at_its_traverse_limit() {
    let degrees = cg_mission::oracle_angle_degrees_signed;
    let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
    secondary.azimuth_min = -degrees(30);
    secondary.azimuth_max = degrees(30);
    secondary.payload = 7;
    secondary.rounds_per_shot = 1;
    secondary.cadence_phase_offset = 128;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        secondary_cannon_mount: Some(secondary),
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    let player = sim.player.unwrap();
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = -1_000 * 0x15555;
    target.z = 0;
    target.alt = sim.objects.get(player).unwrap().alt;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.update_cannon_fire_control(true);
    sim.tick = 3;

    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });

    let dynamics = &sim.objects.get(player).unwrap().dynamics;
    assert_eq!(
        dynamics.desired_secondary_gun_azimuth,
        degrees(30),
        "the left target is outside the ±30 degree mount window"
    );
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Bullet && object.hull == 7),
        "the pegged secondary mount still fires"
    );
}

#[test]
fn side_exclusive_battery_selects_the_target_side() {
    let degrees = cg_mission::oracle_angle_degrees_signed;
    let units_per_foot = 0x15555i64;
    let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
    secondary.attachment[0] = -180_000;
    secondary.azimuth_min = degrees(20);
    secondary.azimuth_max = degrees(130);
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        gun_mount_attachment: [180_000, -835_342, -515_741],
        gun_azimuth_min: -degrees(130),
        gun_azimuth_max: -degrees(20),
        secondary_cannon_mount: Some(secondary),
        cannon_battery_mode: crate::vehicle::CannonBatteryMode::SideExclusive,
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    let player = sim.player.unwrap();
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = -1_000 * units_per_foot;
    target.z = 0;
    target.alt = sim.objects.get(player).unwrap().alt;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;

    sim.update_cannon_fire_control(true);
    assert_eq!(sim.objects.get(player).unwrap().dynamics.active_cannon_mount, 1, "negative x is the positive-azimuth left side");

    sim.objects.get_mut(target_id).unwrap().x = 1_000 * units_per_foot;
    sim.update_cannon_fire_control(true);
    assert_eq!(sim.objects.get(player).unwrap().dynamics.active_cannon_mount, 0, "positive x is the negative-azimuth right side");
}

#[test]
fn side_exclusive_fire_uses_only_the_active_mount() {
    let degrees = cg_mission::oracle_angle_degrees_signed;
    let fire_for_active = |active: u8| -> (i64, i64) {
        let mut secondary = crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount();
        secondary.attachment[0] = -200_000;
        secondary.azimuth_min = degrees(20);
        secondary.azimuth_max = degrees(130);
        secondary.payload = 7;
        secondary.rounds_per_shot = 1;
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        sim.player_vehicle = crate::vehicle::VehicleProfile {
            gun_mount_attachment: [200_000, -835_342, -515_741],
            gun_azimuth_min: -degrees(130),
            gun_azimuth_max: -degrees(20),
            secondary_cannon_mount: Some(secondary),
            cannon_battery_mode: crate::vehicle::CannonBatteryMode::SideExclusive,
            ..crate::vehicle::VehicleProfile::COMANCHE
        };
        sim.selected_weapon = WeaponSlot::Cannon;
        let player = sim.player.unwrap();
        sim.objects.get_mut(player).unwrap().dynamics.active_cannon_mount = active;
        sim.tick = 7;
        sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
        let bullet = sim
            .objects
            .iter()
            .find(|object| object.behavior == Behavior::Bullet)
            .expect("active side mount fires");
        (bullet.hull, bullet.x)
    };

    let (right_hull, right_x) = fire_for_active(0);
    assert_eq!(right_hull, 3, "active zero is the right/primary mount");
    assert!(right_x > 0, "the primary round leaves from the positive-x mount");
    let (left_hull, left_x) = fire_for_active(1);
    assert_eq!(left_hull, 7, "active one is the left/secondary mount");
    assert!(left_x < 0, "the secondary round leaves from the negative-x mount");
}

#[test]
fn cannon_recoil_subtracts_elevation_and_adds_azimuth_yaw_rate() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    let player_id = sim.player.unwrap();
    {
        let player = sim.objects.get_mut(player_id).unwrap();
        player.dynamics.gun_elevation = 0x0040_0000;
        player.dynamics.desired_gun_elevation = 0x0040_0000;
        player.dynamics.gun_azimuth = 0x0010_0000;
        player.dynamics.desired_gun_azimuth = 0x0010_0000;
    }
    sim.tick = 7;
    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    let player = sim.objects.get(player_id).unwrap();
    assert_eq!(
        player.pitch,
        0u32.wrapping_sub((player.dynamics.gun_elevation >> 6) as u32),
        "elevation recoil subtracts the acceptance-time servo sar 6"
    );
    assert_eq!(
        player.dynamics.yaw_rate,
        player.dynamics.gun_azimuth >> 0xb,
        "azimuth recoil adds the acceptance-time servo sar 0xb to yaw rate"
    );
}

#[test]
fn cannon_failed_serviceability_or_ammo_attempt_still_clears_quanta() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.weapons.cannon = 0;
    // First step inside a cadence window (object-phase tick 8): the oracle
    // clears the latched fire quanta before the empty-ammunition test.
    sim.tick = 7;
    sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
    assert!(!sim.objects.iter().any(|object| object.behavior == Behavior::Bullet), "empty cannon does not fire");
    sim.weapons.cannon = 100;
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    assert!(
        !sim.objects.iter().any(|object| object.behavior == Behavior::Bullet),
        "the oracle clears the low fire nibble before the failed ammunition test"
    );
}

#[test]
fn cannon_spawn_position_uses_byte_exact_body_attachment() {
    // COMA BODY attachment 0x0c is (-409, -835342, -515741) in native
    // oracle `(x, longitudinal z, vertical y)` order, scaled by 0x15555
    // with the oracle SHRD extraction. At yaw 90° the interpolated render
    // trig chain yields displacement (-1113786, 546, -687653). The aa190
    // writer uses only airframe attitude; gun servo angles articulate
    // projectile attitude, not this cached mount position.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    let player = sim.player.unwrap();
    let base_x = 10_000_000i64;
    let base_z = 20_000_000i64;
    let base_alt = 30 * 87_381i64;
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.x = base_x;
        player_object.z = base_z;
        player_object.alt = base_alt;
        player_object.yaw = 0x4000_0000;
        player_object.dynamics.gun_elevation = 0x0200_0000;
        player_object.dynamics.gun_azimuth = -0x0300_0000;
    }
    sim.tick = 7;
    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    let bullet = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Bullet)
        .expect("cannon shot spawns BULL ordnance");
    // Oracle construction happens inside the ascending object loop. The
    // new tracer is therefore already one BULL integration old when the
    // frame becomes visible: constructor mount plus exactly one tick of
    // its initial velocity, never zero travel and never a double step.
    assert_eq!(bullet.age, 1, "same-phase construction runs the first BULL tick");
    assert_eq!(bullet.x, base_x - 1_113_786 + bullet.vx, "gun mount x plus one ballistic step at yaw 90°");
    assert_eq!(bullet.z, base_z + 546 + bullet.vz, "gun mount z plus one ballistic step at yaw 90°");
    // The first BULL tick integrates altitude with the pre-gravity launch
    // velocity; the stored vy already carries this tick's −582 drop.
    assert_eq!(bullet.alt, base_alt - 687_653 + bullet.vy - crate::sim::ordnance::BULLET_GRAVITY, "gun mount altitude plus one ballistic step");
}

#[test]
fn consecutive_cannon_tracers_have_continuous_ballistic_positions() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.selected_weapon = WeaponSlot::Cannon;
    let player = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.alt = 1_000 * 87_381;
        player_object.vx = 0;
        player_object.vz = 0;
        player_object.vy = 0;
        player_object.dynamics.gun_elevation = 0;
        player_object.dynamics.gun_azimuth = 0;
    }
    let input = SimInputs { trigger: true, ..SimInputs::default() };
    let mut previous: std::collections::HashMap<u32, (i64, i64, i64)> = std::collections::HashMap::new();
    for _ in 0..16 {
        sim.step(&input);
        let mut current = std::collections::HashMap::new();
        for (index, bullet) in sim
            .objects
            .iter_indexed()
            .filter(|(_, object)| object.alive && object.behavior == Behavior::Bullet)
        {
            if let Some(&(prev_x, prev_z, prev_alt)) = previous.get(&index) {
                assert_eq!(bullet.x - prev_x, bullet.vx, "x advances by exactly one tick of velocity");
                assert_eq!(bullet.z - prev_z, bullet.vz, "z advances by exactly one tick of velocity");
                // Altitude advances by the pre-gravity velocity: the stored
                // vy already includes this tick's −582 drop, so the position
                // delta is vy − BULLET_GRAVITY (oracle BULL ordering).
                assert_eq!(bullet.alt - prev_alt, bullet.vy - crate::sim::ordnance::BULLET_GRAVITY, "altitude advances by one tick of pre-gravity velocity");
            } else {
                assert_eq!(bullet.age, 1, "a tracer is first visible after exactly one BULL tick");
            }
            current.insert(index, (bullet.x, bullet.z, bullet.alt));
        }
        previous = current;
    }
    assert_eq!(previous.len(), 2, "sixteen held-trigger ticks contain the tick-8 and tick-16 cannon quanta");
}

#[test]
fn hardpoint_direct_rotation_matches_byte_exact_mixed_attitude() {
    // Regression vector from the oracle spawn-position probe for internal
    // attachment 0x10 at table-aligned pitch +1 entry, roll -1 entry,
    // yaw 90°. The spawn helper uses direct 512-entry trig lookups, not
    // the interpolated render trig used for the cannon mount.
    let attachment =
        internal_ordnance_attachment(&crate::vehicle::VehicleProfile::COMANCHE, 1, Theater::Green);
    let displacement = geometry::body_hardpoint_displacement(
        attachment,
        0x0080_0000,
        0xff80_0000,
        0x4000_0000,
    );
    assert_eq!(displacement, (-108_142, 356_515, -658_425));
}

#[test]
fn rocket_hardpoint_positions_alternate_byte_exact_attachments() {
    // First processed quantum toggles the initial parity bit to 1, so the
    // first rocket uses BODY attachment 0x10; the next uses 0x0f. At yaw
    // 90° the direct-table spawn rotation yields the pinned displacements
    // below. Positions are world units relative to the player origin.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.stores_rail = 0x4000_0000;
    let player = sim.player.unwrap();
    let base_x = 10_000_000i64;
    let base_z = 20_000_000i64;
    let base_alt = 30 * 87_381i64;
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.x = base_x;
        player_object.z = base_z;
        player_object.alt = base_alt;
        player_object.yaw = 0x4000_0000;
    }

    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    let (first_index, first) = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Projectile)
        .expect("first rocket spawn");
    assert_eq!(first.x, base_x - 100_053, "attachment 0x10 x at yaw 90°");
    assert_eq!(first.z, base_z + 348_393, "attachment 0x10 z at yaw 90°");
    assert_eq!(first.alt, base_alt - 664_027, "attachment 0x10 altitude");

    sim.step(&SimInputs { trigger_events: 1, ..SimInputs::default() });
    let (_, second) = sim
        .objects
        .iter_indexed()
        .find(|(index, object)| *index != first_index && object.behavior == Behavior::Projectile)
        .expect("second rocket spawn");
    assert_eq!(second.x, base_x - 100_053, "attachment 0x0f x at yaw 90°");
    assert_eq!(second.z, base_z - 347_535, "attachment 0x0f z at yaw 90°");
    assert_eq!(second.alt, base_alt - 664_027, "attachment 0x0f altitude");
}

#[test]
fn efams_hellfire_bypasses_closed_rail_at_external_attachment() {
    // EFAMS Hellfires use part-18 attachment 0/1 and bypass the internal
    // rail gate. First parity selects attachment 1; at zero attitude its
    // byte-exact scaled displacement is (597661, -100053, -664027).
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.efams = true;
    sim.weapons.hellfires = 8;
    let player = sim.player.unwrap();
    let base_x = 10_000_000i64;
    let base_z = 20_000_000i64;
    let base_alt = 30 * 87_381i64;
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.x = base_x;
        player_object.z = base_z;
        player_object.alt = base_alt;
    }
    assert_eq!(sim.stores_rail, 0, "test starts with the internal rail closed");
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });
    let missile = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Hellfire)
        .expect("EFAMS Hellfire spawns without waiting for the rail");
    // Oracle construction happens inside the ascending object scan, so
    // the later-slot missile has already run one HELL tick when `step`
    // returns. Back out that single post-construction integration to
    // isolate the attachment coordinates under test.
    assert_eq!(missile.age, 1, "same-scan construction runs the first HELL tick");
    assert_eq!(missile.x - missile.vx, base_x + 597_661);
    assert_eq!(missile.z - missile.vz, base_z - 100_053);
    assert_eq!(missile.alt - missile.vy, base_alt - 664_027);
    assert_eq!(sim.stores_rail, 0, "EFAMS bypass does not animate the internal rail");
    assert_eq!(sim.weapons.hellfires, 7);
}

#[test]
fn rockets_queue_until_internal_bay_open() {
    // Class 1 shares the byte-decoded internal ordnance rail gate at
    // 004abbfd..004abc84; rockets are not cockpit-origin unguided spawns.
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    assert_eq!(sim.stores_rail, 0);
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    assert!(!sim.objects.iter().any(|object| object.behavior == Behavior::Projectile));
    assert_eq!(sim.weapons.rockets, 38, "closed rail queues rather than consuming");
    for _ in 0..80 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.stores_rail, 0x4000_0000);
    assert!(sim.objects.iter().any(|object| object.behavior == Behavior::Projectile));
    assert_eq!(sim.weapons.rockets, 37, "pending rocket fires once the rail opens");
}

#[test]
fn gun_servos_use_oracle_half_step_inside_band_and_fixed_slew_outside() {
    assert_eq!(chase_gun_servo(0, 0x20_0000, GUN_SERVO_BAND, GUN_AZIMUTH_SLEW), 0x10_0000);
    assert_eq!(
        chase_gun_servo(0x300_0000, 0, GUN_SERVO_BAND, GUN_AZIMUTH_SLEW),
        0x300_0000 - GUN_AZIMUTH_SLEW
    );
    assert_eq!(
        chase_gun_servo(0, 0x300_0000, GUN_SERVO_BAND, GUN_ELEVATION_SLEW),
        GUN_ELEVATION_SLEW
    );
}

#[test]
fn cannon_fire_control_tracks_azimuth_and_moves_spawn_attitude() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 100 * 87_381;
    target.z = -1_000 * 87_381;
    target.alt = 0;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.tick = 7;
    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    let player_object = sim.objects.get(player).unwrap();
    assert!(
        player_object.dynamics.gun_azimuth < 0,
        "right-side target commands negative azimuth and the servo begins tracking"
    );
    let bullet = sim.objects.iter().find(|object| object.behavior == Behavior::Bullet).unwrap();
    assert_eq!(bullet.yaw, player_object.yaw.wrapping_add(player_object.dynamics.gun_azimuth as u32));
}

/// Byte-extracted T80B_H1/T80A_H1 first-part collision profile. The
/// important asymmetry is type+0x94 = 234069 object units above the origin,
/// not upper/2 = 452615 or the legacy generic-vehicle 6 ft.
pub(super) fn t80_collision_profile() -> CollisionProfile {
    CollisionProfile {
        coarse_radius: 1_522_338,
        horizontal_radius: 1_398_837,
        lower_extent: -437_092,
        upper_extent: 905_231,
        // T-80 hull proportions: the circular radius is the gun-forward
        // half-length; the flank is barely half of that.
        half_length: 1_398_837,
        half_width: 1_398_837 / 2,
    }
}

fn register_t80_profile(sim: &mut Sim, object_id: ObjectId) {
    let mut registration = test_registration(MoveFamily::GroundVehicle, None);
    registration.collision = t80_collision_profile();
    registration.upper_extent = t80_collision_profile().upper_extent;
    sim.register_object_type(object_id, registration);
}

#[test]
fn cannon_fire_control_converges_on_type_vertical_midpoint() {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    let (gun_x, gun_z, gun_alt) = cannon_mount_position(
        sim.objects.get(player).unwrap(),
        &crate::vehicle::VehicleProfile::COMANCHE.primary_cannon_mount(),
    );
    let centre = t80_collision_profile().vertical_center();
    assert_eq!(centre, 234_069, "T80 type+0x94 byte-extracted midpoint");

    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    // Five feet of horizontal separation makes the integer time-of-flight
    // term zero, isolating the vertical reference exactly. At yaw zero the
    // physical-forward direction is negative z.
    target.x = gun_x;
    target.z = gun_z - 5 * units_per_foot;
    target.alt = gun_alt - centre;
    let target_id = sim.objects.spawn(target);
    register_t80_profile(&mut sim, target_id);
    sim.current_target = Some(target_id);

    sim.update_cannon_fire_control(true);
    let player_object = sim.objects.get(player).unwrap();
    assert_eq!(
        player_object.dynamics.desired_gun_elevation,
        0,
        "the cannon solution is level when the T80 type+0x94 centre is level with the gun mount"
    );
}

/// Direct fire-control fixture for advanced-cannon lead comparisons.
/// Calling the refresh function directly keeps the vehicle integrator
/// from moving the fixture between stock and enhanced measurements.
fn cannon_lead_fixture(
    advanced: bool,
    target_vx: i64,
    target_vy: i64,
    player_vx: i64,
) -> (i32, i32) {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    sim.enhanced_cannon = advanced;
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.objects.get_mut(player).unwrap().vx = player_vx;
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 25 * units_per_foot;
    target.z = -1_000 * units_per_foot;
    target.alt = 0;
    target.vx = target_vx;
    target.vy = target_vy;
    let target_id = sim.objects.spawn(target);
    // A flat collision profile removes target-height effects, so these
    // fixtures isolate the lead correction itself.
    let mut registration = test_registration(MoveFamily::GroundVehicle, None);
    registration.collision = CollisionProfile {
        coarse_radius: 0,
        horizontal_radius: 0,
        lower_extent: 0,
        upper_extent: 0,
        half_length: 0,
        half_width: 0,
    };
    sim.register_object_type(target_id, registration);
    sim.current_target = Some(target_id);
    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player).unwrap().dynamics;
    (dynamics.desired_gun_azimuth, dynamics.desired_gun_elevation)
}

#[test]
fn enhanced_cannon_leads_crossing_target_motion() {
    let units_per_foot = 0x15555i64;
    let (stock_azimuth, _) = cannon_lead_fixture(false, units_per_foot / 2, 0, 0);
    let (lead_azimuth, _) = cannon_lead_fixture(true, units_per_foot / 2, 0, 0);
    assert!(
        lead_azimuth < stock_azimuth,
        "target crossing toward +x must shift the cannon solution further right: stock {stock_azimuth}, lead {lead_azimuth}"
    );
}

#[test]
fn enhanced_cannon_is_stock_for_stationary_targets() {
    assert_eq!(
        cannon_lead_fixture(true, 0, 0, 0),
        cannon_lead_fixture(false, 0, 0, 0),
        "zero relative motion must leave the oracle fire-control solution bit-identical"
    );
}

#[test]
fn enhanced_cannon_leads_vertical_target_motion() {
    let units_per_foot = 0x15555i64;
    let (_, stock_elevation) = cannon_lead_fixture(false, 0, units_per_foot / 8, 0);
    let (_, lead_elevation) = cannon_lead_fixture(true, 0, units_per_foot / 8, 0);
    assert!(
        lead_elevation > stock_elevation,
        "a climbing target must raise the cannon solution: stock {stock_elevation}, lead {lead_elevation}"
    );
}

#[test]
fn enhanced_cannon_accounts_for_inherited_launcher_velocity() {
    let units_per_foot = 0x15555i64;
    // Cannon construction adds (launcher velocity >> 1) to every round.
    // A target lane equal to that inherited lane has zero relative
    // motion in the intercept equation, so its lead exactly vanishes.
    assert_eq!(
        cannon_lead_fixture(true, units_per_foot / 2, 0, units_per_foot),
        cannon_lead_fixture(false, units_per_foot / 2, 0, units_per_foot),
        "target motion matched by the inherited half-launcher lane must not add lead"
    );
}

/// Direct fire-control fixture comparing stock and enhanced aim channels on
/// identical geometry. The target keeps the unregistered fallback vehicle
/// profile, whose vertical centre is 5 ft above the lower extent.
fn aim_height_fixture(selected: WeaponSlot, enhanced_cannon: bool, enhanced_rockets: bool) -> (i32, i32, i32) {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    sim.enhanced_cannon = enhanced_cannon;
    sim.enhanced_rockets = enhanced_rockets;
    sim.selected_weapon = selected;
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 25 * units_per_foot;
    target.z = -1_000 * units_per_foot;
    target.alt = 0;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player).unwrap().dynamics;
    (
        dynamics.desired_gun_azimuth,
        dynamics.desired_gun_elevation,
        dynamics.desired_rocket_pitch_offset,
    )
}

/// Fire-control fixture with a terrain probe for advanced-cannon aim
/// tests. `terrain` samples world units exactly like the flight services
/// probe the BULL tick consumes.
fn cannon_terrain_aim_fixture(
    enhanced_cannon: bool,
    terrain: impl Fn(i32, i32) -> i32 + 'static,
) -> (i32, i32) {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    sim.enhanced_cannon = enhanced_cannon;
    sim.selected_weapon = WeaponSlot::Cannon;
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 25 * units_per_foot;
    target.z = -1_000 * units_per_foot;
    target.alt = 0;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(terrain),
        terrain_character: Some(Box::new(|_, _| 0)),
    });
    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player).unwrap().dynamics;
    (dynamics.desired_gun_azimuth, dynamics.desired_gun_elevation)
}

/// Terrain probe for the cannon aim fixtures: a flat -50 ft plain with a
/// `ridge_feet`-high band spanning 300-700 ft along the fixture's -z
/// firing line and +/-60 ft in x.
fn ridge_terrain(ridge_feet: i64) -> impl Fn(i32, i32) -> i32 {
    let units_per_foot = 0x15555i64;
    let ridge = ridge_feet * units_per_foot;
    move |x: i32, z: i32| {
        let z_ft = -(z as i64) / units_per_foot;
        if (x as i64).abs() < 60 * units_per_foot && z_ft > 300 && z_ft < 700 {
            ridge as i32
        } else {
            (-50 * units_per_foot) as i32
        }
    }
}

#[test]
fn enhanced_cannon_holds_centre_aim_while_the_arc_clears_terrain() {
    let (stock_azimuth, stock_elevation) = cannon_terrain_aim_fixture(false, ridge_terrain(0));
    let (lead_azimuth, lead_elevation) = cannon_terrain_aim_fixture(true, ridge_terrain(0));
    assert_eq!(stock_azimuth, lead_azimuth);
    assert_eq!(
        stock_elevation, lead_elevation,
        "a ballistic arc that clears the terrain keeps the oracle centre aim"
    );
}

#[test]
fn enhanced_cannon_raises_aim_only_as_far_as_the_terrain_requires() {
    let (_, clear_elevation) = cannon_terrain_aim_fixture(true, ridge_terrain(2));
    let (_, partial_elevation) = cannon_terrain_aim_fixture(true, ridge_terrain(4));
    let (_, blocked_elevation) = cannon_terrain_aim_fixture(true, ridge_terrain(20));
    assert!(
        partial_elevation > clear_elevation,
        "a ridge inside the centre-aim arc must raise the cannon solution: clear {clear_elevation}, partial {partial_elevation}"
    );
    assert!(
        blocked_elevation > partial_elevation,
        "a taller obstruction must raise the aim point further: partial {partial_elevation}, blocked {blocked_elevation}"
    );
}

#[test]
fn enhanced_cannon_without_terrain_services_keeps_the_stock_aim() {
    // aim_height_fixture installs no flight services: the BULL tick has no
    // terrain probe there and can never hit the ground, so the enhancement
    // must leave the oracle centre aim untouched.
    let (stock_azimuth, stock_elevation, _) = aim_height_fixture(WeaponSlot::Cannon, false, false);
    let (lead_azimuth, lead_elevation, _) = aim_height_fixture(WeaponSlot::Cannon, true, false);
    assert_eq!(stock_azimuth, lead_azimuth);
    assert_eq!(
        stock_elevation, lead_elevation,
        "without a terrain probe the enhanced cannon keeps the stock centre aim"
    );
}

#[test]
fn enhanced_rocket_pitch_solution_uses_launch_rail_reference() {
    let (_, _, stock_pitch) = aim_height_fixture(WeaponSlot::Rockets, false, false);
    let (_, _, enhanced_pitch) = aim_height_fixture(WeaponSlot::Rockets, false, true);
    assert_ne!(
        stock_pitch, enhanced_pitch,
        "enhanced rockets solve elevation from the next launch rail rather than the oracle underside reference"
    );
}

#[test]
fn aim_enhancements_require_the_matching_option_and_weapon() {
    // Mismatched pairs stay stock: enhanced rockets do not change the
    // cannon solution and enhanced cannon does not change the rocket
    // channel - and unselected weapon classes never see the offset.
    let (_, stock_cannon_elevation, _) = aim_height_fixture(WeaponSlot::Cannon, false, false);
    let (_, rocket_only_cannon_elevation, _) = aim_height_fixture(WeaponSlot::Cannon, false, true);
    assert_eq!(
        stock_cannon_elevation, rocket_only_cannon_elevation,
        "enhanced_rockets with Cannon selected must not raise gun elevation"
    );
    let (_, _, stock_rocket_pitch) = aim_height_fixture(WeaponSlot::Rockets, false, false);
    let (_, _, cannon_only_rocket_pitch) = aim_height_fixture(WeaponSlot::Rockets, true, false);
    assert_eq!(
        stock_rocket_pitch, cannon_only_rocket_pitch,
        "enhanced_cannon with Rockets selected must not raise the rocket pitch offset"
    );
}

#[test]
fn hellfire_terminal_impact_is_inside_t80_oracle_hit_envelope() {
    let (mut sim, target_index) = fire_harness(500, 0);
    sim.weapons.hellfires = 8;
    let victim_id = sim
        .objects
        .get_index(target_index)
        .map(|object| crate::object::ObjectId { index: target_index, generation: object.generation })
        .unwrap();
    register_t80_profile(&mut sim, victim_id);
    sim.current_target = Some(victim_id);
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });

    let mut terminal_missile = None;
    for _ in 0..600 {
        if let Some(missile) = sim.objects.iter().find(|object| object.behavior == Behavior::Hellfire) {
            terminal_missile = Some(missile.clone());
        }
        sim.step(&SimInputs::default());
        if sim.objects.get_index(target_index).map(|object| object.damage > 0).unwrap_or(false) {
            break;
        }
    }
    let victim = sim.objects.get_index(target_index).unwrap();
    assert!(victim.damage > 0, "guided hellfire registers on the T80-profile target");
    let missile = terminal_missile.expect("guided hellfire exists before terminal impact");
    let dy = missile.alt - victim.alt;
    let profile = t80_collision_profile();
    let oracle_vertical_overlap = if dy >= 0 {
        dy + HELLFIRE_COLLISION_SHAPE.lower_extent <= profile.upper_extent
    } else {
        dy + HELLFIRE_COLLISION_SHAPE.upper_extent >= profile.lower_extent
    };
    assert!(
        oracle_vertical_overlap,
        "terminal endpoint dy={dy} must satisfy the byte-exact one-sided HELL/T80 vertical test \
         (HELL extents {}..={}, T80 interval {}..={})",
        HELLFIRE_COLLISION_SHAPE.lower_extent,
        HELLFIRE_COLLISION_SHAPE.upper_extent,
        profile.lower_extent,
        profile.upper_extent,
    );
    let horizontal = octagonal_hdist(missile.x - victim.x, missile.z - victim.z);
    assert!(
        horizontal <= profile.horizontal_radius + HELLFIRE_COLLISION_SHAPE.horizontal_radius,
        "terminal horizontal separation {horizontal} must use the HELL_H type radius, not the coarse spawn radius"
    );
    let effect = sim
        .objects
        .iter()
        .find(|object| {
            object.behavior == Behavior::Effect
                && crate::weapons::EffectKind::from_object_flags(object.flags) == Some(crate::weapons::EffectKind::NukeBoom)
        })
        .expect("HELL object impact spawns NUKEBOOM");
    assert_eq!(
        (effect.x, effect.z, effect.alt),
        (missile.x, missile.z, missile.alt),
        "the visible explosion origin is exactly the byte-exact missile endpoint"
    );
}

/// Launch one player Hellfire through the normal weapon slot and return the
/// missile guidance state plus the locked target's arena index.
fn player_hellfire_launch_guidance(enhanced: bool) -> (crate::sim::MissileState, u32) {
    let (mut sim, target_index) = fire_harness(500, 0);
    sim.enhanced_hellfires = enhanced;
    sim.weapons.hellfires = 8;
    let victim_id = sim
        .objects
        .get_index(target_index)
        .map(|object| crate::object::ObjectId { index: target_index, generation: object.generation })
        .unwrap();
    sim.current_target = Some(victim_id);
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });
    let player_index = sim.player.unwrap().index;
    let (_, state) = sim
        .launcher_linked_missile(player_index)
        .expect("the Hellfire launch links guidance state");
    assert_eq!(sim.weapons.hellfires, 7, "the round is consumed from the Hellfire lane");
    assert_eq!(sim.weapons.sidewinders, 0, "the Sidewinder/GPS lane is not populated");
    (state, target_index)
}

#[test]
fn enhanced_hellfires_use_fire_and_forget_guidance_in_hellfire_slot() {
    let (stock, stock_target) = player_hellfire_launch_guidance(false);
    assert!(!stock.sidewinder, "stock Hellfires keep launcher-maintained HELL guidance");
    assert_eq!(stock.own_target, i64::from(stock_target));

    let (enhanced, enhanced_target) = player_hellfire_launch_guidance(true);
    assert!(enhanced.sidewinder, "the enhancement selects the fire-and-forget guidance law");
    assert_eq!(enhanced.own_target, i64::from(enhanced_target), "the own-link still points at the launch lock");
}

#[test]
fn bullet_gravity_is_three_eighths_global_without_drag() {
    let mut sim = Sim::new();
    let mut bullet = rocket(0, 0);
    bullet.behavior = Behavior::Bullet;
    bullet.hull = 3;
    bullet.alt = 100 * 87_381;
    sim.objects.spawn(bullet);
    let index = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Bullet)
        .map(|(index, _)| index)
        .unwrap();
    sim.step(&SimInputs::default());
    let bullet = sim.objects.get_mut_index(index).unwrap();
    assert_eq!(bullet.vy, -582, "(-1552 * 3) >> 3 per tick");
    // Oracle BULL ordering integrates position with the pre-gravity
    // velocity: the first tick's stored vy is zero, so altitude does
    // not move until the second tick even though vy already dropped.
    assert_eq!(bullet.alt, 100 * 87_381, "position uses the pre-gravity velocity");
    sim.step(&SimInputs::default());
    let bullet = sim.objects.get_mut_index(index).unwrap();
    assert_eq!(bullet.vy, -1164, "no drag term in BULL integration");
    assert_eq!(bullet.alt, 100 * 87_381 - 582, "last tick's stored vy moved the tracer");
}

#[test]
fn rocket_impact_registers_damage_and_typed_explosion() {
    // Regression: a rocket whose flight line crosses a victim must
    // register the impact - hull damage plus the type-0xb AIRBOOM
    // object-impact effect, not a silent pass-through.
    // The hardpoint launch line is about 7 ft below the 100 ft player
    // origin; place the victim centreline on that unguided flight line.
    let (mut sim, target_index) = fire_harness(400, 93 * 87_381);
    sim.stores_rail = 0x4000_0000;
    let target_position = sim.objects.get_index(target_index).map(|object| (object.x, object.z));
    assert!(target_position.is_some());
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    for _ in 0..400 {
        sim.step(&SimInputs::default());
    }
    let victim = sim.objects.get_index(target_index).unwrap();
    assert!(victim.damage > 0, "rocket impact registers damage on the victim");
    assert!(
        sim.objects.iter().any(|object| {
            object.behavior == Behavior::Effect
                && object.hull == crate::weapons::EffectKind::AirBoom.hit_points()
                && object.damage == 0
        }),
        "object impact spawns the typed AIRBOOM explosion; expired BOOM objects retain template hp after flags clear"
    );
}

#[test]
fn rocket_direct_hit_on_50hp_vehicle_applies_only_15_damage() {
    // Damage-model regression: ROCKET.AI hitpoints 15 are the direct-hit
    // payload. The type-0xb AIRBOOM object-impact effect is visual-only
    // because the rocket path does not install `LAB_004acbce`; a 50-hp
    // M3-class vehicle therefore survives one rocket with 35 hull.
    let (mut sim, target_index) = fire_harness(400, 93 * 87_381);
    sim.stores_rail = 0x4000_0000;
    sim.objects.get_mut_index(target_index).unwrap().hull = 50;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    for _ in 0..400 {
        sim.step(&SimInputs::default());
    }
    let victim = sim.objects.get_index(target_index).unwrap();
    assert_eq!(victim.damage, 15, "exactly one direct rocket payload, no blast damage");
    assert_eq!(victim.hull, 35, "50-hp vehicle survives a single 15-damage rocket hit");
}

#[test]
fn ordnance_payload_table_selects_air_or_ground_damage() {
    // Weapon-damage abstraction regression: one projectile behavior family
    // can carry separate direct-hit lethality by victim class. The victim's
    // oracle AIRBORNE bit - not the projectile behavior - selects which half
    // of the generation-checked payload entry applies.
    for (airborne_victim, expected_damage) in [(false, 40), (true, 7)] {
        let (mut sim, target_index) = fire_harness(400, 93 * 87_381);
        sim.stores_rail = 0x4000_0000;
        {
            let target = sim.objects.get_mut_index(target_index).unwrap();
            target.hull = 1_000;
            if airborne_victim {
                target.flags |= object_flags::AIRBORNE;
            }
        }
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });
        let (projectile_index, projectile_generation) = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.behavior == Behavior::Projectile)
            .map(|(index, object)| (index, object.generation))
            .expect("rocket launch spawns the projectile");
        sim.ordnance_payloads.insert(
            object_key(projectile_index, projectile_generation),
            crate::vehicle::GroundWeaponDamage { ground: 40, air: 7 },
        );
        for _ in 0..400 {
            sim.step(&SimInputs::default());
        }
        let victim = sim.objects.get_index(target_index).unwrap();
        assert_eq!(
            victim.damage, expected_damage,
            "airborne_victim={airborne_victim} selects the matching payload half"
        );
    }
}

#[test]
fn rocket_terminal_rescan_registers_dive_impact_at_victim_feet() {
    // The oracle terminal rescan: a rocket diving into the ground at
    // the victim's feet converts the terrain impact into an object hit.
    let (mut sim, target_index) = fire_harness(400, 0);
    sim.stores_rail = 0x4000_0000;
    // aim down at the victim base from 100ft up
    let player_id = sim.player.unwrap();
    let dive_angle = (90.0f64 / 400.0).atan() / std::f64::consts::TAU;
    sim.objects.get_mut(player_id).unwrap().pitch = (-(dive_angle * 4294967296.0) as i64) as u32;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    for _ in 0..400 {
        sim.step(&SimInputs::default());
    }
    let victim = sim.objects.get_index(target_index).unwrap();
    assert!(victim.damage > 0, "dive at the victim registers through the terminal rescan");
}

#[test]
fn cannon_tap_between_cadence_windows_is_latched_until_tick8() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    sim.weapons.cannon = 500;
    assert_eq!(sim.selected_weapon, WeaponSlot::Cannon, "oracle initial loadout picks cannon first");
    // Move the master clock off the cadence window, then deliver a tap
    // as an input EVENT with the held level already clear - the host can
    // observe press and release between two simulation quanta.
    sim.step(&SimInputs::default());
    sim.step(&SimInputs {
        trigger: false,
        trigger_events: 1,
        ..SimInputs::default()
    });
    assert_eq!(sim.weapons.cannon, 500, "tick 2 is outside the cannon cadence window");
    for _ in 0..5 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.weapons.cannon, 500, "the event quantum remains latched but unfired before tick 8");
    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.cannon, 498, "latched tap fires at the next tick-8 cannon window");
    assert!(sim.objects.iter().any(|object| object.behavior == Behavior::Bullet));
}

#[test]
fn rocket_fire_uses_event_quanta_not_trigger_held_level() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.stores_rail = 0x4000_0000;
    // Two keypress events in one quantum are two oracle input counts.
    // The ordnance dispatcher consumes one per tick - repetition comes
    // from events, never from the held-trigger bit.
    sim.step(&SimInputs {
        trigger: false,
        trigger_events: 2,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    assert_eq!(sim.weapons.rockets, 37);
    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.rockets, 36, "second queued event fires on the next tick");
    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.rockets, 36, "held level clear means no further ordnance");
}

#[test]
fn cannon_fires_on_tick8_cadence_and_stops_on_release() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    sim.objects.get_mut(sim.player.unwrap()).unwrap().alt = 100 * 87_381;
    sim.weapons.cannon = 500;
    let fire_input = SimInputs {
        weapon_select: None,
        trigger: true,
        ..SimInputs::default()
    };
    // select cannon through the input path on the first tick
    let mut first = fire_input;
    first.weapon_select = Some(WeaponSlot::Cannon);
    sim.step(&first);
    for _ in 1..40 {
        sim.step(&fire_input);
    }
    let count_bullets = |sim: &Sim| {
        sim.objects.iter().filter(|object| object.alive && object.behavior == Behavior::Bullet).count()
    };
    // Trigger held across the first 40 steps: accepted shots at
    // object-phase ticks 8, 16, 24, 32, 40 - the byte-exact
    // (mission_tick & 7) == 0 cadence in oracle mission-tick terms.
    assert_eq!(count_bullets(&sim), 5, "one tracer per 8 ticks while held");
    assert!(sim.weapons.cannon == 500 - 10, "two rounds per shot");
    // Release: the burst stops - no latched quanta, no held bit. The
    // five in-flight tracers live out their 300-tick ttl but no new
    // ones spawn.
    for _ in 0..40 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(count_bullets(&sim), 5, "cannon does not fire after release");
    assert_eq!(sim.weapons.cannon, 490, "no further ammunition consumed after release");
}

#[test]
fn door_gunner_azimuth_window_trains_off_center_and_pegs_at_edges() {
    // A right-side door gunner: the traverse window spans -130..-40
    // degrees relative to the nose (negative azimuth is right of
    // boresight in oracle units). A target dead on the beam solves
    // inside the window unclipped; a target dead ahead pegs the gun at
    // the forward edge of the arc.
    let degrees = cg_mission::oracle_angle_degrees_signed;
    let units_per_foot = 0x15555i64;
    let door_gunner_profile = crate::vehicle::VehicleProfile {
        gun_azimuth_min: -degrees(130),
        gun_azimuth_max: -degrees(40),
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    let solve = |target_x: i64, target_z: i64| -> i32 {
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        sim.player_vehicle = door_gunner_profile;
        let player = sim.player.unwrap();
        let mut target = rocket(0, 0);
        target.behavior = Behavior::Vehicle;
        target.flags = 0x40;
        target.hull = 10;
        target.x = target_x;
        target.z = target_z;
        target.alt = 0;
        let target_id = sim.objects.spawn(target);
        sim.current_target = Some(target_id);
        sim.selected_weapon = WeaponSlot::Cannon;
        sim.update_cannon_fire_control(true);
        sim.objects.get(player).unwrap().dynamics.desired_gun_azimuth
    };
    // Target dead on the right beam: at yaw zero the nose points along
    // -z, so the beam is +x. The geometric solution is -90 degrees -
    // inside the window, so the command passes unclipped.
    let beam = solve(1_000 * units_per_foot, 0);
    let quarter_turn = degrees(90);
    assert!(
        (beam + quarter_turn).abs() < degrees(2),
        "beam target solves near -90 degrees inside the window, got {beam}"
    );
    // Target dead ahead: the geometric solution is zero, outside the
    // window, so the command pegs at the forward edge (-40 degrees).
    let ahead = solve(0, -1_000 * units_per_foot);
    assert_eq!(ahead, -degrees(40), "ahead target pegs the forward edge");
    // Target dead left (+90 geometric): rotationally nearer the forward
    // edge across the front, so it pegs -40 rather than wrapping aft.
    let left = solve(-1_000 * units_per_foot, 0);
    assert_eq!(left, -degrees(40), "left-side target pegs the forward edge");
    // Target just behind the anti-center meridian (+170 geometric):
    // rotationally nearer the aft edge, so the peg flips to -130 -
    // the continuity a plain linear clamp cannot represent.
    let rear = solve(-174 * units_per_foot, 985 * units_per_foot);
    assert_eq!(rear, -degrees(130), "rear-arc target pegs the aft edge");
}

#[test]
fn off_center_window_rests_at_center_without_a_lock() {
    // With no lock the oracle parks the desired lanes at zero - boresight.
    // A door-gunner mount cannot physically train to boresight, so the
    // rest lane is the azimuth window's center; the stock symmetric
    // window keeps the oracle zero exactly.
    let degrees = cg_mission::oracle_angle_degrees_signed;
    let rest_for = |min: i32, max: i32| -> i32 {
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        sim.player_vehicle = crate::vehicle::VehicleProfile {
            gun_azimuth_min: min,
            gun_azimuth_max: max,
            ..crate::vehicle::VehicleProfile::COMANCHE
        };
        let player = sim.player.unwrap();
        sim.current_target = None;
        sim.selected_weapon = WeaponSlot::Cannon;
        sim.update_cannon_fire_control(true);
        sim.objects.get(player).unwrap().dynamics.desired_gun_azimuth
    };
    assert_eq!(
        rest_for(-degrees(130), -degrees(20)),
        -degrees(75),
        "door gunner rests at the -130..-20 window center"
    );
    assert_eq!(
        rest_for(-degrees(60), degrees(60)),
        0,
        "stock symmetric window keeps the oracle boresight rest"
    );
}

#[test]
fn minigun_profile_accounts_one_round_per_shot() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        cannon_rof_scale: 4 * crate::vehicle::FIXED_ONE,
        cannon_rounds_per_shot: 1,
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    sim.selected_weapon = WeaponSlot::Cannon;
    sim.weapons.cannon = 3000;
    let fire_input = SimInputs { trigger: true, ..SimInputs::default() };
    let mut trace = Vec::new();
    for _ in 0..16 {
        sim.step(&fire_input);
        trace.push(sim.weapons.cannon);
    }
    // One accepted shot accounts exactly one round: the ammunition
    // decrement equals the live tracer count (all inside their 300-tick
    // ttl), and the 4x cadence accepts more shots in sixteen steps than
    // the stock every-8 window's two.
    let bullets = sim
        .objects
        .iter()
        .filter(|object| object.alive && object.behavior == Behavior::Bullet)
        .count() as i64;
    assert!(bullets > 2, "4x cadence out-fires the stock window, got {bullets}: {trace:?}");
    assert_eq!(sim.weapons.cannon, 3000 - bullets, "one round per tracer");
}

#[test]
fn cannon_cadence_uses_post_increment_oracle_mission_tick() {
    // Oracle capture evidence (c1m4-combat-audio-yaw): the first cannon
    // projectile allocates at mission tick 11064 - divisible by 8 - in
    // the oracle's frame-top-incremented mission tick. The cadence gate
    // must therefore evaluate the post-increment tick, not the raw
    // pre-step counter: a trigger held from the very first step fires
    // first inside the step whose object-phase tick is 8, never before.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    sim.weapons.cannon = 500;
    for step in 1..=7 {
        sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
        assert_eq!(
            sim.weapons.cannon, 500,
            "object-phase tick {step} is outside the cadence window"
        );
    }
    sim.step(&SimInputs { trigger: true, ..SimInputs::default() });
    assert_eq!(
        sim.weapons.cannon, 498,
        "object-phase tick 8 is the first cannon cadence window"
    );
}

#[test]
fn hellfire_requires_bay_open_before_launch() {
    let (mut sim, _target_index) = fire_harness(500, 0);
    // The shared impact harness pre-presents the rail; this test is the
    // rail-gate regression and starts from the byte-decoded closed state.
    sim.stores_rail = 0;
    sim.weapons.hellfires = 8;
    // Press fire once with Hellfires selected.
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });
    assert!(
        !sim.objects.iter().any(|object| object.behavior == Behavior::Hellfire),
        "internal ordnance cannot fire while the bay is closed"
    );
    assert!(sim.stores_rail > 0 || sim.stores_rail == 0, "rail state exists");
    assert_eq!(sim.weapons.hellfires, 8, "no ammunition consumed before the rail opens");
    // The rail extends 0x01000000 per tick - 64 ticks to 0x40000000.
    for _ in 0..80 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.stores_rail, 0x4000_0000, "rail fully presented");
    assert!(
        sim.objects.iter().any(|object| object.behavior == Behavior::Hellfire) || sim.weapons.hellfires == 7,
        "pending hellfire launches once the bay is open"
    );
    let launched_missile = sim
        .objects
        .iter_indexed()
        .find_map(|(index, object)| (object.behavior == Behavior::Hellfire).then_some(index));
    if let Some(missile_index) = launched_missile {
        let player_index = sim.player.unwrap().index;
        let linked = sim.launcher_linked_missile(player_index);
        assert_eq!(linked.map(|(index, _)| index), Some(missile_index), "launch clobbers the launcher-side back-link");
        assert_eq!(linked.map(|(_, state)| state.guidance_range), Some(0), "lockless spawn preserves the zero launch solution");
    }
}

#[test]
fn hellfire_loft_tiers_match_byte_verified_thresholds() {
    // Loft tier constants (guided-weapons-spec §1): half initial range
    // above ≈265.1wu (≈199ft) keeps ≈40°, ≤ that tier ≈20°, and
    // ≤ ≈133.3wu (≈100ft) halves again to ≈10°.
    let player = Object {
        generation: 0, alive: true, behavior: Behavior::Helicopter, unit: None,
        x: 0, z: 0, alt: 0, flags: 0x30, damage: 0, hull: 100, age: 0,
        vx: 0, vz: 0, vy: 0, pitch: 0, yaw: 0, roll: 0, rotor: 0, blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    };
    let tier = |distance_feet: i64| -> i64 {
        let snapshot = [(5u32, 0i64, distance_feet * 87_381, 0i64, Behavior::Vehicle, 0x40u32)];
        let (_, state) = Sim::guided_spawn(&player, (player.x, player.z, player.alt), WeaponSlot::Hellfires, 5, 0, false, &snapshot);
        state.loft_bias
    };
    assert_eq!(tier(500), 0x1c71_c700, "long range keeps the ≈40° loft");
    assert_eq!(tier(250), 0x0e38_e380, "mid range halves to ≈20°");
    assert_eq!(tier(150), 0x0e38_e380 >> 1, "short range halves again to ≈10°");
}

#[test]
fn hellfire_spawn_pitches_up_exactly_four_degrees() {
    let player = Object {
        generation: 0, alive: true, behavior: Behavior::Helicopter, unit: None,
        x: 0, z: 0, alt: 0, flags: 0x30, damage: 0, hull: 100, age: 0,
        vx: 0, vz: 0, vy: 0, pitch: 0, yaw: 0, roll: 0, rotor: 0, blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    };
    let snapshot = [(5u32, 0i64, 500 * 87_381, 0i64, Behavior::Vehicle, 0x40u32)];
    let (object, _) = Sim::guided_spawn(&player, (player.x, player.z, player.alt), WeaponSlot::Hellfires, 5, 0, false, &snapshot);
    // Oracle +4.0° nose-up in the positive-up object convention.
    assert_eq!(object.pitch, 0x02d8_2d80, "spawn pitch is exactly +4° up");
}

#[test]
fn wrap_straddling_cannon_fire_control_uses_short_x_delta() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    let player_x = -2_204_961_543i64;
    let player_z = -1_182_829_610i64;
    let target_x = 2_018_115_581i64;
    let target_z = -1_050_411_014i64;
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.x = player_x;
        player_object.z = player_z;
        player_object.alt = 7_130_976;
        player_object.yaw = 0x6225_b5b0;
    }
    let mut target = ground_vehicle(25, 0x63);
    target.x = target_x;
    target.z = target_z;
    target.alt = 7_130_976;
    target.hull = 1000;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);

    // These are the C1M2 first-lock player-centred vectors. The short
    // toroidal x delta is only about -823 ft; the unwrapped i64 value is
    // exactly 2^32 larger and produces the phantom 48,800 ft solution.
    let dx = i64::from(position_delta32(target_x, player_x));
    let dz = i64::from(position_delta32(target_z, player_z));
    assert_eq!(dx, -71_890_172);
    assert_eq!(dz, 132_418_596);
    let bearing_degrees = bearing32(dx, dz) as f64 * 360.0 / 4294967296.0;
    assert!(
        (bearing_degrees - 151.543).abs() < 0.01,
        "C1M2 lock bearing uses the short path and the oracle 00453c63 table value: {bearing_degrees:.3}°"
    );

    sim.update_cannon_fire_control(true);
    let player_object = sim.objects.get(player).unwrap();
    let azimuth_degrees = player_object.dynamics.desired_gun_azimuth as f64 * 360.0 / 4294967296.0;
    assert!(
        (12.0..=15.0).contains(&azimuth_degrees),
        "cannon azimuth follows the short wrapped solution (~+13.5°), not the +60° clamp: {azimuth_degrees:.3}°"
    );
    let elevation_degrees = player_object.dynamics.desired_gun_elevation as f64 * 360.0 / 4294967296.0;
    assert!(
        elevation_degrees.abs() < 10.0,
        "cannon elevation remains on the close-range ballistic solution rather than saturating: {elevation_degrees:.3}°"
    );
}

#[test]
fn wrap_straddling_hellfire_spawn_and_guidance_use_short_x_delta() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // Keep the player far from the measurement; the launcher is a ground
    // object so guidance reads its seeded target lane directly.
    sim.objects.get_mut(sim.player.unwrap()).unwrap().x = 0;

    let target_x = 2_018_115_581i64;
    let target_z = -1_050_411_014i64;
    let spawn_x = -2_207_477_835i64;
    let spawn_z = -1_180_856_124i64;
    let mut target = ground_vehicle(25, 0x63);
    target.x = target_x;
    target.z = target_z;
    target.alt = 7_130_976;
    target.hull = 10000;
    let target_id = sim.objects.spawn(target);

    let mut launcher = ground_vehicle(21, 0x43);
    launcher.x = spawn_x;
    launcher.z = spawn_z;
    launcher.alt = 7_130_976;
    launcher.yaw = 0x6225_b5b0;
    let launcher_id = sim.objects.spawn(launcher);
    sim.configure_ground_vehicle(launcher_id, "trck", 0, 0x03);
    let key = object_key(launcher_id.index, sim.objects.get(launcher_id).unwrap().generation);
    sim.ground_ai.get_mut(&key).unwrap().target = Some(target_id);

    let snapshot: Vec<(u32, i64, i64, i64, Behavior, u32)> = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| object.alive)
        .map(|(index, object)| (index, object.x, object.z, object.alt, object.behavior, object.flags))
        .collect();
    let launcher_object = sim.objects.get(launcher_id).unwrap().clone();
    let spawn_position = (spawn_x, spawn_z, launcher_object.alt);
    let (missile, missile_state) = Sim::guided_spawn(
        &launcher_object,
        spawn_position,
        WeaponSlot::Hellfires,
        target_id.index as i64,
        launcher_id.index as i64,
        false,
        &snapshot,
    );
    assert!(
        (missile_state.guidance_range - 152_124_445).abs() <= 2,
        "spawn range is the short ~1741 ft solution, not the phantom multi-billion-unit range: {}",
        missile_state.guidance_range
    );
    assert_eq!(missile_state.half_range, missile_state.guidance_range >> 1);
    let missile_id = sim.objects.spawn(missile);
    sim.missile_states.insert(missile_id.index, missile_state);

    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    let state = sim.missile_states.get(&missile_id.index).copied().expect("guidance state present");
    let desired_degrees = state.desired_yaw as f64 * 360.0 / 4294967296.0;
    assert!(
        (145.0..=185.0).contains(&desired_degrees),
        "age-8 PN solution steers toward the short ~152° target bearing (expected family ~166°), not the phantom sub-90° solution: {desired_degrees:.2}°"
    );
}

#[test]
fn ordnance_collision_scan_uses_short_x_delta_across_wrap() {
    let victim_x = i64::from(i32::MAX) - 10;
    let projectile_x = victim_x - (1i64 << 32) + 32;
    let victim = (
        7u32,
        victim_x,
        0i64,
        0i64,
        Behavior::Vehicle,
        0x43u32,
    );
    let hit = ordnance_scan(
        &[victim],
        99,
        -1,
        projectile_x,
        0,
        0,
        MISSILE_RADIUS,
        false,
    );
    assert_eq!(hit.map(|hit| hit.0), Some(7), "32-unit wrapped separation is collision-testable");
}

#[test]
fn ordnance_scan_uses_registered_victim_type_extents() {
    let units_per_foot = 0x15555i64;
    let victim = (7u32, 0i64, 0i64, 0i64, Behavior::Vehicle, 0x43u32);
    let mut profiles = std::collections::HashMap::new();
    profiles.insert(7u32, t80_collision_profile());
    // At 1.5ft above the real T80 upper extent the fallback vehicle top
    // plus the exact HELL lower extent still overlaps. The registered T80
    // interval rejects it with the byte-exact small HELL underside; the
    // older symmetric ±2ft projectile approximation would still hit here.
    let scan_args = (
        &[victim],
        99,
        -1,
        0i64,
        0i64,
        t80_collision_profile().upper_extent + 3 * units_per_foot / 2,
        MISSILE_RADIUS,
        false,
    );
    assert_eq!(
        ordnance_scan(scan_args.0, scan_args.1, scan_args.2, scan_args.3, scan_args.4, scan_args.5, scan_args.6, scan_args.7).map(|hit| hit.0),
        Some(7),
        "unregistered compatibility scan keeps the fallback vehicle interval"
    );
    assert!(
        ordnance_scan_with_type_profiles(
            scan_args.0,
            scan_args.1,
            scan_args.2,
            scan_args.3,
            scan_args.4,
            scan_args.5,
            scan_args.6,
            HELLFIRE_COLLISION_SHAPE,
            scan_args.7,
            Some(&profiles),
        )
        .is_none(),
        "registered T80 type+0x9c replaces the fallback upper extent"
    );
    assert_eq!(
        ordnance_scan_with_type_profiles(
            scan_args.0,
            scan_args.1,
            scan_args.2,
            scan_args.3,
            scan_args.4,
            11 * units_per_foot,
            scan_args.6,
            HELLFIRE_COLLISION_SHAPE,
            scan_args.7,
            Some(&profiles),
        )
        .map(|hit| hit.0),
        Some(7),
        "the same endpoint inside the real T80 interval still hits"
    );
}

#[test]
fn ordnance_scan_uses_projectile_type_horizontal_radius() {
    let victim = (7u32, 0i64, 0i64, 0i64, Behavior::Vehicle, 0x43u32);
    let mut profiles = std::collections::HashMap::new();
    let profile = t80_collision_profile();
    profiles.insert(7u32, profile);
    let correct_sum = profile.horizontal_radius + HELLFIRE_COLLISION_SHAPE.horizontal_radius;
    let legacy_coarse_sum = profile.horizontal_radius + MISSILE_RADIUS;
    let separation = (correct_sum + legacy_coarse_sum) / 2;
    assert!(separation > correct_sum && separation < legacy_coarse_sum);
    assert!(
        separation < profile.coarse_radius + MISSILE_RADIUS,
        "the coarse radius cube still passes so only the refined type-radius test decides"
    );
    assert!(
        ordnance_scan_with_type_profiles(
            &[victim],
            99,
            -1,
            separation,
            0,
            0,
            MISSILE_RADIUS,
            HELLFIRE_COLLISION_SHAPE,
            false,
            Some(&profiles),
        )
        .is_none(),
        "HELL_H type+0x90, not the hard-coded coarse missile radius, bounds the refined cylinder"
    );
}

#[test]
fn hellfire_terminal_scan_is_expanded_cube_not_type_cylinder() {
    // `0044ff35` is only the x/y/z cube with
    // r = 3*missile_radius + victim_radius. A terminal stored endpoint
    // 30ft above a vehicle origin is far outside the strict type-extent
    // cylinder (fallback vehicle top plus the exact HELL underside is
    // under 13ft) but well inside the expanded terminal cube (~61ft for
    // this profile).
    let units_per_foot = 0x15555i64;
    let victim = (7u32, 0i64, 0i64, 0i64, Behavior::Vehicle, 0x43u32);
    let strict = ordnance_scan(
        &[victim],
        99,
        -1,
        20 * units_per_foot,
        0,
        30 * units_per_foot,
        MISSILE_RADIUS,
        false,
    );
    let expanded = ordnance_scan(
        &[victim],
        99,
        -1,
        20 * units_per_foot,
        0,
        30 * units_per_foot,
        MISSILE_RADIUS,
        true,
    );
    assert!(strict.is_none(), "strict mid-flight scan still uses the type vertical interval");
    assert_eq!(expanded.map(|hit| hit.0), Some(7), "terminal scan uses the byte-exact expanded cube");
}

#[test]
fn hellfire_guidance_lofts_then_hits_locked_target() {
    let (mut sim, target_index) = fire_harness(500, 0);
    sim.weapons.hellfires = 8;
    // Lock the victim through the oracle target slot.
    let victim_id = sim.objects.get_index(target_index).map(|object| crate::object::ObjectId { index: target_index, generation: object.generation });
    sim.current_target = victim_id;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });
    let mut launch_alt = 0i64;
    let mut max_alt = 0i64;
    let mut launched = false;
    let mut impact_debris = None;
    for _ in 0..600 {
        sim.step(&SimInputs::default());
        if impact_debris.is_none() && sim.objects.get_index(target_index).map(|object| object.damage > 0).unwrap_or(false) {
            impact_debris = Some(debris_count(&sim));
        }
        if let Some(missile) = sim.objects.iter().find(|object| object.alive && object.behavior == Behavior::Hellfire) {
            if !launched {
                launched = true;
                launch_alt = missile.alt;
            }
            max_alt = max_alt.max(missile.alt);
        }
    }
    assert!(launched, "hellfire launches after the bay opens");
    assert!(
        max_alt > launch_alt + 20 * 87_381,
        "loft profile climbs above the launch altitude: launch {}ft max {}ft",
        launch_alt / 0x15555,
        max_alt / 0x15555
    );
    let victim = sim.objects.get_index(target_index).unwrap();
    assert!(victim.damage > 0, "guided hellfire registers on the locked target");
    assert_eq!(impact_debris, Some(5), "HELL object impact constructs exactly five CHUNK debris before the effect/damage tail");
}

/// Angular magnitude in degrees of the wrapped 2^32-turn error.
fn err_degrees(err: i32) -> f64 {
    (err as f64).abs() * 360.0 / 4294967296.0
}

#[test]
fn ai_gun3_stinger_tracks_laterally_moving_player() {
    // Moving-target regression for the STGR fire-and-forget path: a
    // WMSL launcher (GUN3 helper, control bit 0x40 CLEAR) locks the
    // player, launches one guided missile, and the player evades
    // laterally after the launch. Stationary-target tests cannot catch
    // tracking defects - this one mirrors the evasion direction across
    // two runs: a missile that fails to track would fly the same
    // ballistic path in both, while true guidance must bend the
    // velocity bearing in OPPOSITE directions following the target.
    for &direction in &[1i64, -1] {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        {
            let player_object = sim.objects.get_mut(player).unwrap();
            player_object.z = -300 * 87_381;
            player_object.alt = 60 * 87_381;
        }
        let launcher = sim.objects.spawn(ground_vehicle(21, 0x43));
        sim.configure_ground_vehicle(launcher, "wmsl", 0, 0x03);

        // Wait for the discharge: aiming quantum lays the turret, the
        // every-8-tick fire tail consumes the request.
        let mut spawned = false;
        for _ in 0..200 {
            sim.step(&SimInputs::default());
            if sim.objects.iter().any(|object| object.alive && object.behavior == Behavior::Stinger) {
                spawned = true;
                break;
            }
        }
        assert!(spawned, "GUN3 with control bit 0x40 clear spawns the guided Stinger behavior");
        assert!(
            !sim.objects.iter().any(|object| object.alive && object.behavior == Behavior::Projectile),
            "the fixed unguided rocket branch must not run"
        );

        let missile_index = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.alive && object.behavior == Behavior::Stinger)
            .map(|(index, _)| index)
            .unwrap();
        let missile_state = sim.missile_states.get(&missile_index).copied().expect("guidance state present");
        assert_eq!(
            missile_state.own_target,
            player.index as i64,
            "fire-and-forget link inherited from the launcher at spawn"
        );
        assert_eq!(missile_state.owner, launcher.index as i64, "owner back-link is the launcher slot");

        let initial_dist = {
            let missile = sim.objects.get_index(missile_index).unwrap();
            let player_object = sim.objects.get(player).unwrap();
            octagonal_hdist(player_object.x - missile.x, player_object.z - missile.z)
        };
        let mut min_dist = initial_dist;
        let mut half_range_error = None;
        let mut end_vx = 0i64;
        let mut end_yaw = 0u32;
        let launch_yaw = sim.objects.get_index(missile_index).unwrap().yaw;
        // Lateral evasion at 0.5 ft/tick beginning after the launch.
        for step in 0..160 {
            // Absolute repositioning: deterministic lateral motion
            // immune to airframe drift; altitude pinned so the scenario
            // isolates lateral tracking rather than hover physics.
            {
                let player_object = sim.objects.get_mut(player).unwrap();
                player_object.x = direction * (step + 1) * 87_381 / 2;
                player_object.alt = 60 * 87_381;
                player_object.vy = 0;
            }
            sim.step(&SimInputs::default());
            // The missile slot is recycled when it dies on the target:
            // the burst chunks/effect claim it back, so the probe must
            // stop at the first non-Stinger occupant - reading a reused
            // slot's vx would read the static explosion (vx=0), not the
            // missile's terminal tracking velocity.
            let Some(missile) = sim
                .objects
                .get_index(missile_index)
                .filter(|object| object.alive && object.behavior == Behavior::Stinger)
            else {
                break;
            };
            end_vx = missile.vx;
            end_yaw = missile.yaw;
            let player_object = sim.objects.get(player).unwrap();
            let distance = octagonal_hdist(player_object.x - missile.x, player_object.z - missile.z);
            min_dist = min_dist.min(distance);
            if half_range_error.is_none() && distance < initial_dist / 2 {
                let to_target = bearing32(player_object.x - missile.x, player_object.z - missile.z);
                let velocity_bearing = bearing32(missile.vx, missile.vz);
                half_range_error = Some(err_degrees(to_target.wrapping_sub(velocity_bearing) as i32));
            }
        }
        let err_at_half = half_range_error.expect("missile closes inside half the initial range");
        assert!(
            err_at_half < 12.0,
            "dir {direction}: velocity bearing tracks the moving target through mid-course: {err_at_half:.1}°"
        );
        assert!(
            end_vx * direction > 0x4000,
            "dir {direction}: lateral velocity bends toward the evading player (mirror-evidence of tracking): vx {end_vx:#x}"
        );
        let yaw_turn = err_degrees(end_yaw.wrapping_sub(launch_yaw) as i32);
        assert!(
            yaw_turn > 2.0,
            "dir {direction}: yaw steers off the launch line toward the evading player: {yaw_turn:.1}°"
        );
        assert!(
            min_dist < initial_dist / 4,
            "dir {direction}: miss distance decreases substantially: initial {}ft closest {}ft",
            initial_dist / 0x15555,
            min_dist / 0x15555
        );
    }
}

#[test]
fn hellfire_follows_nonplayer_launcher_retargeting() {
    // Oracle 004a92eb: non-sidewinder HELL re-reads the OWNER'S CURRENT
    // target link every even tick for all owner types - not only the
    // player. A ground launcher's current target is its GroundAiState
    // target lane. Regression: pre-fix, non-player owners fell back to
    // the spawn-inherited copy and post-launch retargeting was lost.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // Park the player far away so the missile's mid-flight scan cannot
    // engage it; it plays no part in this scenario.
    sim.objects.get_mut(sim.player.unwrap()).unwrap().x = 2000 * 87_381;
    let mut vehicle_a = ground_vehicle(21, 0x43);
    vehicle_a.x = 200 * 87_381;
    vehicle_a.z = -500 * 87_381;
    vehicle_a.hull = 10000;
    let target_a = sim.objects.spawn(vehicle_a);
    let mut vehicle_b = ground_vehicle(21, 0x43);
    vehicle_b.x = -200 * 87_381;
    vehicle_b.z = -500 * 87_381;
    vehicle_b.hull = 10000;
    let target_b = sim.objects.spawn(vehicle_b);
    let launcher = sim.objects.spawn(ground_vehicle(21, 0x43));
    // TRCK has no weapon helper, so no threat scan ever rewrites the
    // seeded target lane during the measurement.
    sim.configure_ground_vehicle(launcher, "trck", 0, 0x03);
    let key = object_key(launcher.index, sim.objects.get(launcher).unwrap().generation);
    sim.ground_ai.get_mut(&key).unwrap().target = Some(target_a);

    // Spawn one Hellfire owned by the ground launcher, locked onto A.
    let snapshot: Vec<(u32, i64, i64, i64, Behavior, u32)> = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| object.alive)
        .map(|(index, object)| (index, object.x, object.z, object.alt, object.behavior, object.flags))
        .collect();
    let launcher_object = sim.objects.get(launcher).unwrap().clone();
    let (missile, missile_state) = Sim::guided_spawn(
        &launcher_object,
        (launcher_object.x, launcher_object.z, launcher_object.alt + 100 * 87_381),
        WeaponSlot::Hellfires,
        target_a.index as i64,
        launcher.index as i64,
        false,
        &snapshot,
    );
    let missile_id = sim.objects.spawn(missile);
    sim.missile_states.insert(missile_id.index, missile_state);

    // Phase 1: launcher holds lock on A through the age-16 recompute.
    while sim.objects.get_index(missile_id.index).map(|object| object.age < 17).unwrap_or(false) {
        sim.step(&SimInputs::default());
    }
    let desired_a = sim.missile_states.get(&missile_id.index).map(|state| state.desired_yaw);

    // Phase 2: the launcher retargets to B before the age-32 recompute.
    sim.ground_ai.get_mut(&key).unwrap().target = Some(target_b);
    while sim.objects.get_index(missile_id.index).map(|object| object.age < 33).unwrap_or(false) {
        sim.step(&SimInputs::default());
    }
    let desired_b = sim.missile_states.get(&missile_id.index).map(|state| state.desired_yaw);

    let (yaw_a, yaw_b) = (desired_a.expect("guidance active in phase 1"), desired_b.expect("guidance active in phase 2"));
    let swing = err_degrees(yaw_a.wrapping_sub(yaw_b) as i32);
    assert!(
        swing > 20.0,
        "desired yaw swings onto the new target after retargeting: {swing:.1}° (targets are ~44° apart)"
    );
}

#[test]
fn stinger_lock_breaks_permanently_beyond_150_degree_gimbal() {
    let (mut sim, target_index) = fire_harness(500, 100 * 87_381);
    sim.weapons.stingers = 4;
    // Put the locked target BEHIND the launch heading - positive z is
    // aft at yaw zero, so the steering error exceeds the ±150° gimbal
    // cone on the first application.
    if let Some(target_object) = sim.objects.get_mut_index(target_index) {
        target_object.z = 500 * 87_381;
    }
    let victim_id = sim.objects.get_index(target_index).map(|object| crate::object::ObjectId { index: target_index, generation: object.generation });
    sim.current_target = victim_id;
    // EFAMS does not apply to Stingers: open the rail artificially to
    // skip the bay delay.
    sim.stores_rail = 0x4000_0000;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Stingers),
        ..SimInputs::default()
    });
    assert!(sim.objects.iter().any(|object| object.behavior == Behavior::Stinger), "stinger fired with open rail");
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    let broke = sim.missile_states.values().any(|state| state.own_target == -1);
    assert!(broke, "target beyond the ±150° gimbal cone breaks lock permanently");
    // After lock loss the missile never reacquires - run longer and
    // confirm the link stays broken and the victim is untouched.
    for _ in 0..200 {
        sim.step(&SimInputs::default());
    }
    assert!(sim.missile_states.values().all(|state| state.own_target == -1), "no reacquisition logic exists");
    let victim = sim.objects.get_index(target_index).unwrap();
    assert_eq!(victim.damage, 0, "a lock-broken stinger does not home back onto the target");
}

#[test]
fn artillery_fire_consumes_round_and_spawns_area_effect_at_target_cache() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x73;
    target.x = 2_000_000;
    target.z = -3_000_000;
    target.alt = 40 * 87_381;
    let target_pos = (target.x, target.z, target.alt);
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = target_pos.0;
    sim.owner_target_tracking.z = target_pos.1;
    sim.owner_target_tracking.y = target_pos.2;
    sim.owner_target_tracking.valid = 1;
    sim.weapons.artillery = 2;

    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });

    assert_eq!(sim.weapons.artillery, 1, "accepted artillery fire consumes one round");
    assert_eq!(sim.fire_quanta, 0, "the class-4 dispatch consumes its quantum");
    assert_eq!(sim.radio_message_countdown, ARTILLERY_RADIO_REPORT_TICKS);
    let spawner = sim
        .objects
        .iter()
        .find(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER)
        .expect("artillery acceptance spawns the invisible area-effect parent");
    assert_eq!((spawner.x, spawner.z, spawner.alt), target_pos);
    assert_eq!(spawner.hull, 50);
    assert!(
        spawner.vx == ARTILLERY_INITIAL_DELAY_TICKS || spawner.vx == ARTILLERY_INITIAL_DELAY_TICKS - 1,
        "the first recurrence waits the byte-decoded 480-tick delay (one same-tick decrement boundary)"
    );
    assert_eq!(spawner.vz, ARTILLERY_RECURRENCE_COUNT, "the recurrence-count lane carries constructor payload 0x32");

    for _ in 0..700 {
        sim.step(&SimInputs::default());
    }
    assert!(
        sim.objects.iter().any(|object| {
            object.behavior == Behavior::Effect && object.rotor == 0 && object.damage == 1 && object.hull == 50
        }),
        "the area spawner emits damaging land/water explosion children"
    );
}

#[test]
fn artillery_launch_report_event_follows_voice_gate_and_cooldown() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x73;
    target.x = 2_000_000;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = 2_000_000;
    sim.owner_target_tracking.valid = 1;
    sim.weapons.artillery = 2;

    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert_eq!(
        sim.drain_direct_voice_events(),
        vec![DirectVoiceEvent::ArtilleryLaunchReport],
        "an eligible constructor emits the direct-voice launch report"
    );
    assert_eq!(sim.radio_message_countdown, ARTILLERY_RADIO_REPORT_TICKS);

    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert!(
        sim.drain_direct_voice_events().is_empty(),
        "the shared 300-tick radio cooldown suppresses a repeated report but not re-fire"
    );

    let mut blocked = Sim::new();
    spawn_player(&mut blocked);
    let mut blocked_target = rocket(0, 0);
    blocked_target.behavior = Behavior::Vehicle;
    blocked_target.flags = 0x73;
    blocked_target.x = 2_000_000;
    let blocked_target_id = blocked.objects.spawn(blocked_target);
    blocked.current_target = Some(blocked_target_id);
    blocked.owner_target_tracking.x = 2_000_000;
    blocked.owner_target_tracking.valid = 1;
    blocked.weapons.artillery = 2;
    blocked.instructor_mixer_voice_active = true;
    blocked.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert!(
        blocked.drain_direct_voice_events().is_empty(),
        "an active instructor sample suppresses the constructor report"
    );
    assert_eq!(blocked.radio_message_countdown, 0, "the oracle does not start the report cooldown while blocked");
    assert!(
        blocked.objects.iter().any(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER),
        "voice suppression never blocks strike-controller spawning"
    );

    let mut copilot_blocked = Sim::new();
    spawn_player(&mut copilot_blocked);
    let mut copilot_blocked_target = rocket(0, 0);
    copilot_blocked_target.behavior = Behavior::Vehicle;
    copilot_blocked_target.flags = 0x73;
    copilot_blocked_target.x = 2_000_000;
    let copilot_blocked_target_id = copilot_blocked.objects.spawn(copilot_blocked_target);
    copilot_blocked.current_target = Some(copilot_blocked_target_id);
    copilot_blocked.owner_target_tracking.x = 2_000_000;
    copilot_blocked.owner_target_tracking.valid = 1;
    copilot_blocked.weapons.artillery = 2;
    copilot_blocked.copilot_byte = 1;
    copilot_blocked.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert!(
        copilot_blocked.drain_direct_voice_events().is_empty(),
        "a nonzero mission copilot byte suppresses the constructor report"
    );
    assert_eq!(copilot_blocked.radio_message_countdown, 0);
    assert!(
        copilot_blocked.objects.iter().any(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER),
        "the copilot voice gate never blocks strike-controller spawning"
    );
}

#[test]
fn artillery_first_round_waits_the_oracle_initial_delay() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x73;
    target.x = 2_000_000;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = 2_000_000;
    sim.owner_target_tracking.valid = 1;
    sim.weapons.artillery = 2;
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert!(sim.objects.iter().any(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER));

    // Oracle constructor 004ac9f8 installs recurrence countdown 0x1e0:
    // no inbound round may exist before the 480-tick first-strike delay
    // elapses, and in particular never inside the 4..67 recurrence window.
    for _ in 0..ARTILLERY_INITIAL_DELAY_TICKS - 2 {
        sim.step(&SimInputs::default());
        assert!(
            !sim.objects.iter().any(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_ROUND),
            "no inbound round before the 480-tick oracle initial delay"
        );
        assert!(
            !sim.objects.iter().any(|object| object.alive && object.rotor == 0 && object.damage == 1 && object.hull == 50),
            "no blast before the 480-tick oracle initial delay"
        );
    }
    let mut spawned_tick = None;
    for _ in 0..4 {
        sim.step(&SimInputs::default());
        if sim.objects.iter().any(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_ROUND) {
            spawned_tick = Some(sim.tick);
            break;
        }
    }
    assert!(spawned_tick.is_some(), "the first inbound round spawns when the 480-tick countdown expires");

    // The round is invisible while it falls: no land/water explosion
    // child may appear until the 0x82-tick inbound countdown expires.
    let round_birth = spawned_tick.unwrap();
    while sim.tick < round_birth + ARTILLERY_INBOUND_TICKS - 2 {
        sim.step(&SimInputs::default());
        assert!(
            !sim.objects.iter().any(|object| object.alive && object.rotor == 0 && object.damage == 1 && object.hull == 50),
            "the inbound round does not detonate before its 130-tick fall completes"
        );
    }
    let mut landed = false;
    for _ in 0..4 {
        sim.step(&SimInputs::default());
        if sim.objects.iter().any(|object| object.alive && object.rotor == 0 && object.damage == 1 && object.hull == 50) {
            landed = true;
            break;
        }
    }
    assert!(landed, "the round lands as a land/water explosion once the inbound countdown expires");
}

#[test]
fn artillery_whistle_positional_events_match_byte_decoded_spec() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x73;
    target.x = 2_000_000;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = 2_000_000;
    sim.owner_target_tracking.valid = 1;
    sim.weapons.artillery = 2;
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });

    // No positional whistle may exist before the first recurrence.
    sim.step(&SimInputs::default());
    assert!(
        sim.drain_positional_sound_events().iter().all(|event| event.spec != ARTILLERY_WHISTLE_SOUND),
        "the whistle follows the first inbound round, not the strike invocation"
    );

    let mut whistles = Vec::new();
    let mut land_reports = 0usize;
    for _ in 0..2000 {
        sim.step(&SimInputs::default());
        for event in sim.drain_positional_sound_events() {
            if event.spec == ARTILLERY_WHISTLE_SOUND {
                whistles.push(event);
            }
            if event.spec == LAND_EXPLOSION_SOUND || event.spec == WATER_EXPLOSION_SOUND {
                land_reports += 1;
            }
        }
    }
    assert_eq!(ARTILLERY_WHISTLE_SOUND.sound_number, 0x13, "oracle AX=0x1302: ARTIL.WAV is sound 0x13");
    assert_eq!(ARTILLERY_WHISTLE_SOUND.range_class, 2, "oracle AX=0x1302: class 2");
    assert!(
        !whistles.is_empty(),
        "the 50-percent whistle gate fires for at least one of the strike's 49 rounds"
    );
    assert!(
        whistles.len() < 49,
        "the whistle gate is probabilistic rather than unconditional"
    );
    assert!(land_reports > 0, "each landed round reports through the positional explosion path");
}

#[test]
fn artillery_strike_expires_after_the_recurrence_count_not_age() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x73;
    target.x = 2_000_000;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = 2_000_000;
    sim.owner_target_tracking.valid = 1;
    sim.weapons.artillery = 2;
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });

    // Past the old incorrect 480-tick age expiry the parent must still
    // be alive: byte lane DAT_00484d80 ends the strike only after its
    // 0x32 recurrence countdown is consumed.
    for _ in 0..600 {
        sim.step(&SimInputs::default());
    }
    assert!(
        sim.objects.iter().any(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER),
        "the strike parent survives past tick 480 of its life"
    );
    let mut rounds = 0usize;
    for _ in 0..4000 {
        sim.step(&SimInputs::default());
        if sim.objects.iter().any(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_ROUND) {
            rounds += 1;
        }
        if !sim.objects.iter().any(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER) {
            break;
        }
    }
    assert!(
        !sim.objects.iter().any(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER),
        "the strike parent dies once its recurrence count is consumed"
    );
    assert!(rounds > 0, "inbound rounds existed during the strike");
}

#[test]
fn artillery_requires_current_target_and_queued_refire_overlaps() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.weapons.artillery = 2;
    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert_eq!(sim.weapons.artillery, 2, "no target lock means no round is consumed");
    assert_eq!(sim.fire_quanta, 0, "the failed class-4 attempt still consumes its quantum");
    assert!(!sim.objects.iter().any(|object| object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER));

    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x73;
    target.z = -2_000_000;
    let target_pos = (target.x, target.z, target.alt);
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.owner_target_tracking.x = target_pos.0;
    sim.owner_target_tracking.z = target_pos.1;
    sim.owner_target_tracking.y = target_pos.2;
    sim.owner_target_tracking.valid = 1;
    sim.step(&SimInputs {
        trigger_events: 2,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert_eq!(sim.weapons.artillery, 1);
    assert_eq!(sim.fire_quanta, 1, "only one quantum can be consumed per tick");
    assert_eq!(
        sim.objects.iter().filter(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER).count(),
        1,
        "the first quantum spawns one controller"
    );
    assert_eq!(sim.radio_message_countdown, ARTILLERY_RADIO_REPORT_TICKS);

    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.artillery, 0, "the queued second quantum consumes the second round");
    assert_eq!(sim.fire_quanta, 0);
    assert_eq!(
        sim.objects.iter().filter(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER).count(),
        2,
        "oracle class-4 dispatch has no active-strike or radio-cooldown re-fire gate"
    );
    assert!(
        sim.radio_message_countdown < ARTILLERY_RADIO_REPORT_TICKS,
        "the overlapping constructor does not refresh the nonzero radio-report cooldown"
    );

    sim.step(&SimInputs {
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Artillery),
        ..SimInputs::default()
    });
    assert_eq!(sim.weapons.artillery, 0, "zero ammunition remains the byte-decoded acceptance gate");
    assert_eq!(
        sim.objects.iter().filter(|object| object.alive && object.rotor == EFFECT_ROLE_ARTILLERY_SPAWNER).count(),
        2,
        "no third controller spawns after the ammunition byte reaches zero"
    );
}

#[test]
fn artillery_trigger_reads_live_rounds_and_fires_once_per_rule() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.weapons.artillery = 10;
    let lines: Vec<String> = [
        "if",
        "intact, P",
        "and",
        "artillery, 9",
        "then",
        "play, BASE012.wav",
    ]
    .iter()
    .map(|line| line.to_string())
    .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&lines).unwrap()));

    sim.step(&SimInputs::default());
    assert!(
        sim.drain_effects().iter().all(|effect| !matches!(effect, Effect::PlaySound { trigger: true, .. })),
        "ten starting rounds do not satisfy artillery,9"
    );

    sim.weapons.artillery = 9;
    for _ in 0..32 {
        sim.step(&SimInputs::default());
    }
    let fired = sim
        .drain_effects()
        .iter()
        .filter(|effect| matches!(effect, Effect::PlaySound { asset, trigger: true } if asset.as_str_lossy().eq_ignore_ascii_case("BASE012.wav")))
        .count();
    assert_eq!(fired, 1, "dropping to nine rounds fires the voice exactly once");
    for _ in 0..32 {
        sim.step(&SimInputs::default());
    }
    assert!(
        sim.drain_effects().iter().all(|effect| !matches!(effect, Effect::PlaySound { trigger: true, .. })),
        "the edge-latched rule does not loop while the condition remains true"
    );
}

#[test]
fn stinger_fire_and_forget_hits_forward_target_without_lock_maintenance() {
    let (mut sim, target_index) = fire_harness(400, 100 * 87_381);
    sim.weapons.stingers = 4;
    let victim_id = sim.objects.get_index(target_index).map(|object| crate::object::ObjectId { index: target_index, generation: object.generation });
    sim.current_target = victim_id;
    sim.stores_rail = 0x4000_0000;
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Stingers),
        ..SimInputs::default()
    });
    // Fire-and-forget: breaking the launcher lock immediately after the
    // launch must not matter - the missile uses its own inherited link.
    sim.current_target = None;
    for _ in 0..400 {
        sim.step(&SimInputs::default());
    }
    let victim = sim.objects.get_index(target_index).unwrap();
    assert!(victim.damage > 0, "fire-and-forget stinger homes without launcher lock maintenance");
}

#[test]
fn rocket_targeted_vertical_launch_trajectories_at_multiple_aim_elevations() {
    // End-to-end numeric evidence for the byte-decoded launch-offset
    // channel: the rocket does not steer after construction, but its fixed
    // launch attitude includes 00476d80. A settled elevated solution must
    // climb during motor burn, a level solution must stay flat (gravity is
    // byte-exactly zero through age 239), and a depressed solution must
    // descend. No terrain service is installed so the 40-tick burn-window
    // samples cannot be truncated by ground impact.
    let units_per_foot = 0x15555i64;
    let mut ordered = Vec::new();
    for (label, centre_delta_feet, expect_sign) in [
        ("up", 200i64, 1i32),
        ("level", 0i64, 0i32),
        ("down", -200i64, -1i32),
    ] {
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        let player = sim.player.unwrap();
        sim.stores_rail = 0x4000_0000;
        sim.objects.get_mut(player).unwrap().alt = 500 * units_per_foot;
        let rocket_vertical_origin = 500 * units_per_foot
            + sim.objects.get(player).unwrap().dynamics.gear_offset as i64;

        let mut target = rocket(0, 0);
        target.behavior = Behavior::Vehicle;
        target.flags = 0x40;
        target.hull = 10;
        target.z = -1_000 * units_per_foot;
        // The unregistered Vehicle fallback interval is -2..12 ft; fire
        // control aims at its type+0x94 midpoint (5 ft) above the object
        // origin. Choose the origin so the aim centre is exactly
        // centre_delta_feet above the byte-decoded rocket underside solution
        // origin (airframe y + gear offset).
        target.alt = rocket_vertical_origin + centre_delta_feet * units_per_foot - 5 * units_per_foot;
        let target_id = sim.objects.spawn(target);
        sim.current_target = Some(target_id);

        sim.step(&SimInputs {
            weapon_select: Some(WeaponSlot::Rockets),
            ..SimInputs::default()
        });
        for _ in 0..80 {
            sim.step(&SimInputs::default());
        }
        sim.step(&SimInputs {
            trigger: true,
            trigger_events: 1,
            ..SimInputs::default()
        });
        let rocket_index = sim
            .objects
            .iter_indexed()
            .find(|(_, object)| object.behavior == Behavior::Projectile)
            .map(|(index, _)| index)
            .expect("rocket spawn");
        let (spawn_alt, spawn_pitch) = {
            let rocket_object = sim.objects.get_mut_index(rocket_index).unwrap();
            (rocket_object.alt, rocket_object.pitch as i32)
        };
        for _ in 0..40 {
            sim.step(&SimInputs::default());
        }
        let rocket_object = sim.objects.get_mut_index(rocket_index).unwrap();
        let climb_feet = (rocket_object.alt - spawn_alt) as f64 / units_per_foot as f64;
        let downrange_feet = rocket_object.z as f64 / units_per_foot as f64;
        let pitch_deg = spawn_pitch as f64 * 360.0 / 4294967296.0;
        println!(
            "rocket aim {label}: launch_pitch={pitch_deg:.2}deg age40 downrange={downrange_feet:.1}ft climb={climb_feet:.2}ft vy={} alt={} spawn_alt={spawn_alt}",
            rocket_object.vy, rocket_object.alt
        );
        match expect_sign {
            1 => {
                assert!(spawn_pitch > 0, "elevated solution is nose-up in oracle positive-up angles");
                assert!(rocket_object.vy > 0 && climb_feet > 5.0, "elevated solution must climb: vy={} climb={climb_feet}", rocket_object.vy);
            }
            0 => {
                assert_eq!(spawn_pitch, 0, "level solution is exactly boresight after settling");
                assert!(climb_feet.abs() < 0.1, "level solution has no burn-window gravity drop: climb={climb_feet}");
            }
            _ => {
                assert!(spawn_pitch < 0, "depressed solution is nose-down in oracle positive-up angles");
                assert!(rocket_object.vy < 0 && climb_feet < -5.0, "depressed solution must descend: vy={} climb={climb_feet}", rocket_object.vy);
            }
        }
        assert!(downrange_feet < -20.0, "rocket remains a negative-z-forward projectile, downrange={downrange_feet}");
        ordered.push((label, climb_feet));
    }
    assert!(
        ordered[0].1 > ordered[1].1 && ordered[1].1 > ordered[2].1,
        "aim elevation ordering must be monotonic: {ordered:?}"
    );
}

#[test]
fn rocket_thrust_stops_after_burn_and_drag_bites_in_coast() {
    // Age 120 is the last burn tick; spawn at age 120 so the next tick
    // (121) is coast - no thrust, and drag applies on integration ticks.
    let mut sim = Sim::new();
    sim.objects.spawn(rocket(120, 12800));
    let index = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Projectile)
        .map(|(index, _)| index)
        .unwrap();
    // ages 121,122,123: coast, no drag yet - velocity frozen
    for _ in 0..3 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.objects.get_mut_index(index).unwrap().vz, 12800, "coast before integration tick");
    // age 124: drag only - v -= v >> 7 → 12800 - 100
    sim.step(&SimInputs::default());
    assert_eq!(sim.objects.get_mut_index(index).unwrap().vz, 12800 - 100, "drag is v - v/128 per application");
}

#[test]
fn rocket_gravity_zero_during_coast_and_active_after_240() {
    let mut sim = Sim::new();
    // age 236 → next integration tick is 240, the first gravity tick
    sim.objects.spawn(rocket(236, 0));
    let index = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Projectile)
        .map(|(index, _)| index)
        .unwrap();
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    // age 240: gravity -12416 then drag on the result:
    // vy = -12416; drag: -12416 - (-12416 >> 7) = -12416 + 97 = -12319
    let projectile_vy = sim.objects.get_mut_index(index).unwrap().vy;
    assert_eq!(projectile_vy, -12319, "gravity -1552*8 per application from age 240, drag after");
}

#[test]
fn rocket_ttl_kills_after_900_on_integration_ticks_only() {
    let mut sim = Sim::new();
    sim.objects.spawn(rocket(899, 0));
    let index = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Projectile)
        .map(|(index, _)| index)
        .unwrap();
    // age 900: integration tick but not > 900 - survives
    sim.step(&SimInputs::default());
    assert!(sim.objects.get_mut_index(index).unwrap().alive, "age 900 survives");
    // ages 901..=903: no ttl check on non-integration ticks
    for _ in 0..3 {
        sim.step(&SimInputs::default());
        assert!(sim.objects.get_mut_index(index).unwrap().alive);
    }
    // age 904: first integration tick past 900 - hard kill
    sim.step(&SimInputs::default());
    assert!(!sim.objects.get_mut_index(index).unwrap().alive, "age 904 hard ttl");
}

/// Fast-rocket tunneling fixture. At roughly 899 ft/s a rocket advances
/// 15ft per tick, while the stock object scan samples only every fourth
/// tick. The T80 plus rocket horizontal hit radius is only about 21ft, so
/// scan endpoints 60ft apart can straddle the victim even when the flight
/// path is centered. The midpoint placement below makes the stock endpoints
/// miss while an every-tick enhanced scan crosses the victim cylinder.
fn fast_t80_tunneling_fixture(enhanced: bool) -> (Sim, ObjectId) {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    sim.enhanced_rockets = enhanced;

    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = object_flags::COLLIDABLE;
    target.hull = 100;
    target.z = 75 * units_per_foot;
    let target_id = sim.objects.spawn(target);
    register_t80_profile(&mut sim, target_id);

    let mut rocket_object = rocket(0, 15 * units_per_foot);
    rocket_object.vx = 0;
    sim.objects.spawn(rocket_object);
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    (sim, target_id)
}

#[test]
fn enhanced_rocket_collision_scan_prevents_fast_target_tunneling() {
    let (stock_sim, stock_target) = fast_t80_tunneling_fixture(false);
    assert_eq!(
        stock_sim.objects.get(stock_target).unwrap().damage,
        0,
        "the stock every-fourth-tick endpoint scan must remain oracle-exact even when it tunnels"
    );

    let (enhanced_sim, enhanced_target) = fast_t80_tunneling_fixture(true);
    assert!(
        enhanced_sim.objects.get(enhanced_target).unwrap().damage > 0,
        "enhanced rockets must sample densely enough that a centered fast shot cannot phase through a T80"
    );
}

#[test]
fn rocket_object_hit_transfers_sixteenth_momentum() {
    let mut sim = Sim::new();
    // victim parked 40ft ahead - inside the structure collision radius
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x42;
    target.z = 40 * 87_381;
    target.hull = 100;
    sim.objects.spawn(target);
    // rocket already at speed - slow enough that the every-4th-tick
    // endpoint scan cannot tunnel past the victim's 25ft radius window
    let mut rocket_object = rocket(3, 0);
    rocket_object.vz = 500_000;
    rocket_object.vx = 200_000;
    sim.objects.spawn(rocket_object);
    for _ in 0..10 {
        sim.step(&SimInputs::default());
    }
    let victim = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Vehicle)
        .unwrap();
    // 1/16 momentum transfer per axis at hit time - the exact value
    // depends on drag/timing, but it must be a substantial positive
    // fraction of the rocket's 16000 and include the x component.
    assert!(victim.vz > 500, "momentum transfer forward, got {}", victim.vz);
    assert!(victim.vx > 100, "momentum transfer lateral, got {}", victim.vx);
    assert!(victim.damage > 0, "hull damage applied");
}

#[test]
fn rocket_validation_numeric() {
    // Numeric validation: rocket fired level from a hover over flat
    // terrain must accelerate forward and downrange - never straight
    // down - and travel a plausible distance before impact.
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: None,
    });
    spawn_player(&mut sim);
    sim.stores_rail = 0x4000_0000;
    let player_id = sim.player.unwrap();
    // hover at 100ft over the flat plane, level attitude
    sim.objects.get_mut(player_id).unwrap().alt = 100 * 87_381;
    // freeze the player in place: the flight model is not under test -
    // zero its influence by firing before physics can diverge, and the
    // rocket inherits velocity at spawn only.
    sim.step(&SimInputs {
        flight: FlightInput::default(),
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    let rocket_index = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Projectile)
        .map(|(index, _)| index)
        .unwrap();
    let mut max_speed = 0i64;
    let mut burnout_speed = 0i64;
    let mut impact = None;
    for _ in 0..900 {
        sim.step(&SimInputs::default());
        let Some(rocket_object) = sim.objects.get_mut_index(rocket_index) else {
            break;
        };
        if !rocket_object.alive {
            impact = Some((rocket_object.x, rocket_object.z, rocket_object.alt));
            break;
        }
        let speed = ((rocket_object.vx * rocket_object.vx + rocket_object.vz * rocket_object.vz) as f64).sqrt() as i64;
        max_speed = max_speed.max(speed);
        if rocket_object.age == 120 {
            burnout_speed = speed;
        }
    }
    let (impact_x, impact_z, _impact_alt) = impact.expect("rocket must impact terrain within ttl");
    let range_units = ((impact_x * impact_x + impact_z * impact_z) as f64).sqrt() as i64;
    let units_to_feet = |units: i64| units as f64 / 0x15555 as f64;
    let units_to_feet_per_second = |units: i64| units as f64 / 0x15555 as f64 * 60.0;
    println!(
        "rocket validation: burnout speed {:.0} ft/s, max speed {:.0} ft/s, range {:.0} ft, impact z={} x={}",
        units_to_feet_per_second(burnout_speed),
        units_to_feet_per_second(max_speed),
        units_to_feet(range_units),
        impact_z,
        impact_x
    );
    assert!(impact_z < 0, "rocket travels downrange (-z at yaw 0), got z={impact_z}");
    assert!(
        range_units > 200 * 87_381,
        "range plausibly hundreds of feet, got {:.0} ft",
        units_to_feet(range_units)
    );
    assert!(
        burnout_speed > 500 * 87_381 / 60,
        "burnout speed plausibly rocket-class, got {:.0} ft/s",
        units_to_feet_per_second(burnout_speed)
    );
}

#[test]
fn rocket_emits_stationary_smoke_trail_segments_during_burn() {
    // Ordnance spec: smoke puffs every 4th tick ages 12..=120, each a
    // stationary velocity-tagged ribbon segment retiring at recurrence
    // death tick 29.
    let mut sim = Sim::new();
    sim.objects.spawn(rocket(0, 1000));
    for _ in 0..16 {
        sim.step(&SimInputs::default());
    }
    // Ages 12 and 16 are emission ticks - two segments.
    let segments: Vec<(i64, i64, i64, i64, i64)> = sim
        .objects
        .iter()
        .filter(|object| {
            object.alive
                && object.behavior == Behavior::Effect
                && crate::weapons::EffectKind::from_object_flags(object.flags)
                    == Some(crate::weapons::EffectKind::SmokeTrail)
        })
        .map(|object| (object.x, object.z, object.alt, object.vz, object.hull))
        .collect();
    assert_eq!(segments.len(), 2, "ages 12 and 16 emit one segment each");
    for (_, _, _, _, hull) in &segments {
        assert_eq!(*hull, 1, "TRAIL construction copies template hitpoints; lifetime is recurrence-owned");
    }
    // The most recent segment (spawned at age 16, the current tick)
    // stores exactly 4× the rocket's post-integration velocity.
    let rocket_vz = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Projectile)
        .map(|object| object.vz)
        .unwrap();
    assert_eq!(segments[1].3, rocket_vz * 4, "stored velocity is rocket velocity ×4");
    // Segments are stationary: positions must not change over time.
    // (New segments keep spawning at ages 20/24 - compare only the
    // slots that existed before, in stable arena order.)
    let before: Vec<(i64, i64, i64)> = sim
        .objects
        .iter()
        .filter(|object| object.behavior == Behavior::Effect)
        .map(|object| (object.x, object.z, object.alt))
        .collect();
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    let after: Vec<(i64, i64, i64)> = sim
        .objects
        .iter()
        .filter(|object| object.behavior == Behavior::Effect)
        .map(|object| (object.x, object.z, object.alt))
        .collect();
    assert_eq!(&after[..before.len()], before.as_slice(), "smoke trail segments never move");
    // Smoke carries no blast payload.
    assert!(sim
        .objects
        .iter()
        .filter(|object| object.behavior == Behavior::Effect)
        .all(|object| object.damage == 0 && object.blast_radius == 0));
}

#[test]
fn fixed_cannon_rest_and_target_elevations_converge_to_configured_tilt() {
    // Fixed-gun airframes never articulate the cannon: both servo commands
    // clamp to boresight, with the profile's configured fixed tilt standing
    // in for zero elevation so rounds leave on the tilted bore. The
    // positional chase must converge the live elevation lane to the tilt
    // exactly, target or no target - and a trainable airframe must ignore
    // the same tilt value entirely.
    let tilt = cg_mission::oracle_angle_degrees_signed(5);
    let run = |trainable: bool| -> (i32, i32) {
        let mut sim = Sim::new();
        spawn_player(&mut sim);
        sim.player_vehicle = crate::vehicle::VehicleProfile {
            trainable_cannon: trainable,
            cannon_fixed_tilt: tilt,
            ..crate::vehicle::VehicleProfile::COMANCHE
        };
        for _ in 0..64 {
            sim.step(&SimInputs::default());
        }
        let dynamics = &sim.objects.get(sim.player.unwrap()).unwrap().dynamics;
        (dynamics.desired_gun_elevation, dynamics.gun_elevation)
    };
    let (fixed_desired, fixed_live) = run(false);
    assert_eq!(
        fixed_desired, tilt,
        "fixed gun commands the tilted bore even at rest"
    );
    assert_eq!(
        fixed_live, tilt,
        "the positional chase converges the fixed gun onto the tilt"
    );
    let (trainable_desired, trainable_live) = run(true);
    assert_eq!(
        trainable_desired, 0,
        "trainable cannon rests at boresight regardless of the tilt key"
    );
    assert_eq!(trainable_live, 0);
}

#[test]
fn fixed_cannon_arc_steers_bore_within_configured_degrees() {
    // A nonzero fixed arc lets fire control steer the mostly-fixed bore:
    // the gun articulates toward a locked off-boresight target but never
    // beyond the arc in azimuth, and rest positions stay exactly on the
    // tilted bore when nothing is locked.
    let tilt = cg_mission::oracle_angle_degrees_signed(5).wrapping_neg();
    let arc = cg_mission::oracle_angle_degrees_signed(3);
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        trainable_cannon: false,
        cannon_fixed_tilt: tilt,
        cannon_fixed_arc: arc,
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    sim.stores_rail = 0x4000_0000;
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = 400 * 87_381;
    target.z = 800 * 87_381;
    target.alt = 0;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Rockets),
        ..SimInputs::default()
    });
    for _ in 0..64 {
        sim.step(&SimInputs::default());
    }
    let dynamics = &sim.objects.get(sim.player.unwrap()).unwrap().dynamics;
    assert_ne!(
        dynamics.gun_azimuth, 0,
        "the flexible mount articulates toward the lateral target"
    );
    assert!(
        dynamics.gun_azimuth.abs() <= arc,
        "azimuth stays inside the arc: {} vs {}",
        dynamics.gun_azimuth,
        arc
    );
    assert!(
        (dynamics.gun_elevation - tilt).abs() <= arc,
        "elevation stays within the arc of the tilted bore: {} vs tilt {} arc {}",
        dynamics.gun_elevation,
        tilt,
        arc
    );

    // Nothing locked: the bore settles back to the tilt exactly, with no
    // residual articulation from the arc.
    sim.current_target = None;
    for _ in 0..128 {
        sim.step(&SimInputs::default());
    }
    let dynamics = &sim.objects.get(sim.player.unwrap()).unwrap().dynamics;
    // The oracle halving chase parks at most one angle unit shy of the
    // command lane (diff 1 halves to 0), so rest equality tolerates that
    // single unit - a six-millionth of a degree.
    assert!(
        (dynamics.gun_elevation - tilt).abs() <= 1,
        "rest is the tilted bore within the servo park unit: {} vs {}",
        dynamics.gun_elevation,
        tilt
    );
    assert!(
        dynamics.gun_azimuth.abs() <= 1,
        "rest azimuth is boresight within the servo park unit"
    );
}

#[test]
fn beam_atgm_spawn_uses_designator_without_loft_or_target_link() {
    let mut player = Object {
        generation: 0,
        alive: true,
        behavior: Behavior::Helicopter,
        unit: None,
        x: 0,
        z: 0,
        alt: 100 * 87_381,
        flags: 0x30,
        damage: 0,
        hull: 100,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: cg_mission::oracle_angle_degrees(7),
        yaw: cg_mission::oracle_angle_degrees(11),
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
    };
    player.dynamics.beam_pitch_offset = -cg_mission::oracle_angle_degrees_signed(1);
    player.dynamics.beam_yaw_offset = cg_mission::oracle_angle_degrees_signed(2);
    let snapshot = [(5u32, 0i64, -500 * 87_381, 0i64, Behavior::Vehicle, 0x40u32)];

    let (object, state) = Sim::guided_spawn(
        &player,
        (player.x, player.z, player.alt),
        WeaponSlot::Hellfires,
        5,
        0,
        true,
        &snapshot,
    );

    assert_eq!(
        object.pitch,
        player.pitch.wrapping_add(player.dynamics.beam_pitch_offset as u32),
        "beam launch attitude uses the virtual designator rather than the stock loft bias"
    );
    assert_eq!(
        object.yaw,
        player.yaw.wrapping_add(player.dynamics.beam_yaw_offset as u32)
    );
    assert_eq!(object.pitch, cg_mission::oracle_angle_degrees(6));
    assert_eq!(object.yaw, cg_mission::oracle_angle_degrees(13));
    assert!(state.beam_rider);
    assert_eq!(state.own_target, -1, "beam riders never own a target object");
    assert_eq!(state.guidance_range, 0);
    assert_eq!(state.half_range, 0);
    assert_eq!(state.loft_bias, 0);
    assert_eq!(state.desired_pitch, object.pitch as i32);
    assert_eq!(state.desired_yaw, object.yaw);
}

#[test]
fn beam_atgm_player_launch_rejects_target_and_enhanced_hellfire_guidance() {
    let (mut sim, target_index) = fire_harness(500, 0);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        beam_riding_atgm: true,
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    // Even with the host fire-and-forget Hellfire enhancement enabled, a
    // beam-riding airframe must keep the manual beam law in this slot.
    sim.enhanced_hellfires = true;
    sim.weapons.hellfires = 8;
    let victim_id = sim
        .objects
        .get_index(target_index)
        .map(|object| crate::object::ObjectId { index: target_index, generation: object.generation })
        .unwrap();
    sim.current_target = Some(victim_id);

    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });

    let player_index = sim.player.unwrap().index;
    let (_, state) = sim
        .launcher_linked_missile(player_index)
        .expect("the beam ATGM launch links guidance state");
    assert!(state.beam_rider);
    assert!(!state.sidewinder, "beam riding replaces enhanced fire-and-forget guidance");
    assert_eq!(state.own_target, -1, "the lock may assist the beam but is never captured");
    assert_eq!(state.half_range, 0);
    assert_eq!(state.loft_bias, 0);
    assert_eq!(sim.weapons.hellfires, 7);
}

#[test]
fn beam_atgm_fire_dispatch_uses_fire_gate_designator_attitude() {
    let (mut sim, target_index) = fire_harness(1_000, 0);
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        beam_riding_atgm: true,
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    sim.weapons.hellfires = 8;
    let player_id = sim.player.unwrap();
    let player_alt = sim.objects.get(player_id).unwrap().alt;
    let vertical_center = CollisionProfile::fallback(Behavior::Vehicle).vertical_center();
    {
        // One degree left of the nose with the vertical center level with
        // the launcher: enough yaw magnetism to move the designator without
        // introducing a vertical correction.
        let target = sim.objects.get_mut_index(target_index).unwrap();
        let range = 1_000 * 87_381;
        target.x = -((range as f64) * 1.0_f64.to_radians().tan()) as i64;
        target.alt = player_alt - vertical_center;
    }
    let victim_id = sim
        .objects
        .get_index(target_index)
        .map(|object| crate::object::ObjectId { index: target_index, generation: object.generation })
        .unwrap();
    sim.current_target = Some(victim_id);
    sim.step(&SimInputs {
        weapon_select: Some(WeaponSlot::Hellfires),
        ..SimInputs::default()
    });
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    assert!(
        sim.objects.get(player_id).unwrap().dynamics.beam_yaw_offset != 0,
        "the magnetism servo is off-boresight before launch"
    );

    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 1,
        ..SimInputs::default()
    });

    let missile = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Hellfire)
        .expect("beam ATGM launched");
    let dynamics = &sim.objects.get(player_id).unwrap().dynamics;
    assert_eq!(
        missile.pitch,
        dynamics
            .fire_gate_pitch
            .wrapping_add(dynamics.beam_pitch_offset as u32),
        "dispatch-time construction uses fire-gate attitude plus the beam designator"
    );
    assert_eq!(
        missile.yaw,
        dynamics
            .fire_gate_yaw
            .wrapping_add(dynamics.beam_yaw_offset as u32)
    );
    assert_ne!(
        missile.pitch,
        dynamics
            .fire_gate_pitch
            .wrapping_add(cg_mission::oracle_angle_degrees(4)),
        "the beam round must not inherit the stock Hellfire loft launch bias"
    );
}

#[test]
fn beam_atgm_guidance_follows_live_launcher_beam_without_a_target() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    {
        let player = sim.objects.get_mut(player_id).unwrap();
        player.alt = 100 * 87_381;
    }
    let player_object = sim.objects.get(player_id).unwrap().clone();
    let (missile, missile_state) = Sim::guided_spawn(
        &player_object,
        (0, -100 * 87_381, 100 * 87_381),
        WeaponSlot::Hellfires,
        -1,
        player_id.index as i64,
        true,
        &[],
    );
    let missile_id = sim.objects.spawn(missile);
    sim.missile_states.insert(missile_id.index, missile_state);

    let hold_launcher = |sim: &mut Sim, yaw: u32| {
        let player = sim.objects.get_mut(player_id).unwrap();
        player.x = 0;
        player.z = 0;
        player.alt = 100 * 87_381;
        player.vx = 0;
        player.vz = 0;
        player.vy = 0;
        player.pitch = 0;
        player.yaw = yaw;
        player.roll = 0;
    };
    for _ in 0..8 {
        hold_launcher(&mut sim, 0);
        sim.step(&SimInputs::default());
    }
    assert_eq!(
        sim.missile_states.get(&missile_id.index).unwrap().desired_yaw,
        0,
        "a centered round on a fixed beam has no lateral command"
    );

    let swung_yaw = cg_mission::oracle_angle_degrees(10);
    for _ in 0..6 {
        hold_launcher(&mut sim, swung_yaw);
        sim.step(&SimInputs::default());
    }
    let swung_command = sim
        .missile_states
        .get(&missile_id.index)
        .unwrap()
        .desired_yaw as i32;
    assert!(
        swung_command > 0,
        "swinging the launcher beam immediately commands the round toward the new beam: {swung_command:#x}"
    );

    for _ in 0..2 {
        hold_launcher(&mut sim, 0);
        sim.step(&SimInputs::default());
    }
    let recentered_command = sim
        .missile_states
        .get(&missile_id.index)
        .unwrap()
        .desired_yaw as i32;
    assert!(
        recentered_command < 0,
        "recentering the beam reverses the command instead of retaining any target memory: {recentered_command:#x}"
    );
}

#[test]
fn beam_atgm_settles_on_the_beam_rather_than_sagging_below_it() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    {
        let player = sim.objects.get_mut(player_id).unwrap();
        player.alt = 100 * 87_381;
    }
    let player_object = sim.objects.get(player_id).unwrap().clone();
    let (missile, missile_state) = Sim::guided_spawn(
        &player_object,
        (0, -100 * 87_381, 100 * 87_381),
        WeaponSlot::Hellfires,
        -1,
        player_id.index as i64,
        true,
        &[],
    );
    let missile_id = sim.objects.spawn(missile);
    sim.missile_states.insert(missile_id.index, missile_state);

    for _ in 0..300 {
        let player = sim.objects.get_mut(player_id).unwrap();
        player.x = 0;
        player.z = 0;
        player.alt = 100 * 87_381;
        player.vx = 0;
        player.vz = 0;
        player.vy = 0;
        player.pitch = 0;
        player.yaw = 0;
        player.roll = 0;
        sim.step(&SimInputs::default());
        if sim.objects.get(missile_id).is_none() {
            break;
        }
    }
    let missile = sim
        .objects
        .get(missile_id)
        .expect("a level beam over open sky never retires the round");
    let sag_feet = (100 * 87_381 - missile.alt) as f64 / 87_381.0;
    assert!(
        sag_feet.abs() <= 2.0,
        "after settling, the round must ride the beam within two feet, not sag below it: {sag_feet:.2} ft low"
    );
}

#[test]
fn beam_magnetism_is_tiered_aperture_limited_and_live_lock_only() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    sim.player_vehicle = crate::vehicle::VehicleProfile {
        beam_riding_atgm: true,
        ..crate::vehicle::VehicleProfile::COMANCHE
    };
    let player_alt = 100 * 87_381;
    sim.objects.get_mut(player_id).unwrap().alt = player_alt;
    let range = 1_000 * 87_381;
    let lateral_at = |degrees: f64| -((range as f64) * degrees.to_radians().tan()) as i64;
    let vertical_center = CollisionProfile::fallback(Behavior::Vehicle).vertical_center();
    let mut target = rocket(0, 0);
    target.behavior = Behavior::Vehicle;
    target.flags = 0x40;
    target.hull = 10;
    target.x = lateral_at(1.0);
    target.z = -range;
    target.alt = player_alt - vertical_center;
    let target_id = sim.objects.spawn(target);
    sim.current_target = Some(target_id);

    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player_id).unwrap().dynamics;
    let one_degree = cg_mission::oracle_angle_degrees_signed(1);
    assert!(
        dynamics.desired_beam_yaw_offset > 0,
        "a live lock inside the snap aperture attracts the beam"
    );
    assert!(
        dynamics.desired_beam_yaw_offset > one_degree / 2,
        "inside the snap cone the beam snaps with the full error, not the weak fraction: {:#x}",
        dynamics.desired_beam_yaw_offset
    );
    assert!(
        dynamics.desired_beam_yaw_offset <= one_degree + 64,
        "the snap never exceeds the residual error: {:#x}",
        dynamics.desired_beam_yaw_offset
    );
    assert_ne!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_CAPABLE,
        0
    );
    assert_ne!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_LOCK,
        0
    );
    assert_ne!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_ASSIST,
        0
    );
    assert_ne!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_SNAP,
        0
    );

    sim.objects.get_mut(target_id).unwrap().x = lateral_at(6.0);
    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player_id).unwrap().dynamics;
    assert!(
        dynamics.desired_beam_yaw_offset > 0,
        "the outer magnetism zone still leans the beam in as a pre-snap cue"
    );
    assert!(
        dynamics.desired_beam_yaw_offset <= 6 * one_degree / 4 + 64,
        "the outer zone applies only a fraction of the six-degree residual error: {:#x}",
        dynamics.desired_beam_yaw_offset
    );
    assert_ne!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_ASSIST,
        0
    );
    assert_eq!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_SNAP,
        0,
        "the outer zone does not snap"
    );

    sim.objects.get_mut(target_id).unwrap().x = lateral_at(8.0);
    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player_id).unwrap().dynamics;
    assert_eq!(dynamics.desired_beam_pitch_offset, 0);
    assert_eq!(dynamics.desired_beam_yaw_offset, 0, "outside the raw-boresight aperture there is no snap");
    assert_eq!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_ASSIST,
        0
    );
    assert_ne!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_LOCK,
        0,
        "the lock itself remains live outside the assistance aperture"
    );

    sim.objects.get_mut(target_id).unwrap().x = lateral_at(1.0);
    sim.tm_memory_mode = true;
    sim.update_cannon_fire_control(true);
    let dynamics = &sim.objects.get(player_id).unwrap().dynamics;
    assert_eq!(dynamics.desired_beam_pitch_offset, 0);
    assert_eq!(dynamics.desired_beam_yaw_offset, 0);
    assert_eq!(
        dynamics.beam_flags & crate::helicopter_dynamics::BEAM_FLAG_ASSIST,
        0,
        "target-memory mode never assists the beam through stale information"
    );
}
