use super::*;

#[test]
fn manual_gear_and_bay_inputs_drive_oracle_actuator_rails() {
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: None,
    });
    spawn_player(&mut sim);
    sim.step(&SimInputs {
        gear_toggle: true,
        stores_toggle: true,
        ..SimInputs::default()
    });
    let player_id = sim.player.unwrap();
    let player_object = sim.objects.get(player_id).unwrap();
    assert_eq!(player_object.dynamics.gear_channel, 0x4f00_0000, "deployed gear starts retracting");
    assert!(player_object.dynamics.gear_moving);
    assert_eq!(sim.stores_rail, 0x0100_0000, "closed bay starts opening");
    assert!(sim.rail_animating);

    for _ in 0..80 {
        sim.step(&SimInputs::default());
    }
    let player_object = sim.objects.get(player_id).unwrap();
    assert_eq!(player_object.dynamics.gear_channel, 0, "gear rail reaches the retracted endpoint");
    assert!(!player_object.dynamics.gear_moving);
    assert_eq!(sim.stores_rail, 0x4000_0000, "bay rail reaches the open endpoint");
    assert!(!sim.rail_animating);

    sim.step(&SimInputs {
        gear_toggle: true,
        stores_toggle: true,
        ..SimInputs::default()
    });
    let player_object = sim.objects.get(player_id).unwrap();
    assert_eq!(player_object.dynamics.gear_channel, 0x0100_0000, "next gear command reverses toward deployed");
    assert_eq!(sim.stores_rail, 0x3f00_0000, "next bay command reverses toward closed");
}

#[test]
fn rotor_engine_input_latches_oracle_spool_actuator() {
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: None,
    });
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player_id).unwrap();
        player_object.dynamics.rotor_rail = 0x4000_0000;
        player_object.dynamics.rotor_reversing = true;
        player_object.dynamics.rotor_moving = false;
    }
    sim.step(&SimInputs { rotor_toggle: true, ..SimInputs::default() });
    let player_object = sim.objects.get(player_id).unwrap();
    assert_eq!(player_object.dynamics.rotor_rail, 0x3fe0_0000, "running rotor starts spooling down");
    assert!(player_object.dynamics.rotor_moving);
}

#[test]
fn replay_control_frame_bypasses_assist_processing() {
    let make_replay_sim = || {
        let mut sim = Sim::new();
        let mut services = flat_flight_services();
        services.tuning.flight_model = crate::config::FlightModel::Advanced;
        services.tuning.assists.limit_cyclic_range = true;
        sim.flight = Some(services);
        spawn_player(&mut sim);
        // Keep the spawned airframe above the contact plane so the
        // ground-contact early return cannot erase attitude on tick 1.
        sim.objects.get_mut(sim.player.unwrap()).unwrap().alt = 0x80000 * 50;
        sim
    };
    let replay_frame = crate::replay::OracleControlFrame::new([0x40, 0, 0, 0x80, 0, 0, 0, 0x08]);
    let mut replay_sim = make_replay_sim();
    let player_id = replay_sim.player.unwrap();
    let before_step_object = replay_sim.objects.get(player_id).unwrap().clone();
    let mut expected_object = before_step_object.clone();
    let mut expected_dynamics = before_step_object.dynamics;
    let sin_table = crate::flight::SinTable::new();
    crate::helicopter_dynamics::integrate_airframe(
        &mut expected_object,
        &mut expected_dynamics,
        &replay_frame.physics_control_frame(),
        0,
        0,
        true,
        |angle| sin_table.sin(angle),
        |angle| sin_table.cos(angle),
    );

    replay_sim.step(&SimInputs { oracle_control: Some(replay_frame), ..SimInputs::default() });
    let actual_object = replay_sim.objects.get(player_id).unwrap();
    assert_eq!(actual_object.roll, expected_object.roll);
    assert_eq!(actual_object.pitch, expected_object.pitch);
    assert_eq!(actual_object.yaw, expected_object.yaw);
    assert_eq!(actual_object.dynamics.rotor_rail, expected_dynamics.rotor_rail);
    assert_eq!(actual_object.dynamics.collective_eff, expected_dynamics.collective_eff);

    // The same semantic axis ordinarily enters the input mapper at byte
    // 0x40, but the configured cyclic-range assist scales it to 0x18.
    // Replay must not receive that second assist pass.
    let mut live_sim = make_replay_sim();
    live_sim.step(&SimInputs {
        flight: FlightInput { roll: 0x200, collective: 0x200, ..FlightInput::default() },
        ..SimInputs::default()
    });
    assert_ne!(
        live_sim.objects.get(live_sim.player.unwrap()).unwrap().roll,
        actual_object.roll,
        "live input is assist-transformed while replay bytes are post-assist"
    );
}

#[test]
fn semantic_altitude_lock_matches_packed_control_physics() {
    let make_sim = || {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        let player_id = sim.player.unwrap();
        let player = sim.objects.get_mut(player_id).unwrap();
        player.dynamics.external_altitude_target = 0x100000;
        player.dynamics.agl = 0;
        player.dynamics.agl_prev = 0;
        player.dynamics.agl_prev2 = 0;
        sim
    };

    let mut live_sim = make_sim();
    live_sim.step(&SimInputs {
        flight: FlightInput { collective: 0x200, ..FlightInput::default() },
        altitude_lock: true,
        ..SimInputs::default()
    });

    let mut replay_sim = make_sim();
    // Easy mode forces byte6 bits 0x20/0x40 in the live mapper; byte 7's
    // Advanced-response bit is clear in both frames.
    let packed = crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 0, 0, 0x70, 0]);
    replay_sim.step(&SimInputs { oracle_control: Some(packed), ..SimInputs::default() });

    let live = live_sim.objects.get(live_sim.player.unwrap()).unwrap();
    let replay = replay_sim.objects.get(replay_sim.player.unwrap()).unwrap();
    assert_eq!(live.dynamics.target, 0x100000);
    assert_eq!(live.dynamics.target, replay.dynamics.target);
    assert_eq!(live.dynamics.collective_eff, replay.dynamics.collective_eff);
    assert_eq!(live.dynamics.collective_eff, 0xff);
}

#[test]
fn replay_special_command_updates_external_target_without_axis_confusion() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let command_parameter = 0x0000_4000u32;
    let control_frame = crate::replay::OracleControlFrame::new([
        command_parameter as u8,
        (command_parameter >> 8) as u8,
        (command_parameter >> 16) as u8,
        (command_parameter >> 24) as u8,
        0,
        (0x0d << 1) | 1,
        0x10,
        0x08,
    ]);
    sim.step(&SimInputs { oracle_control: Some(control_frame), ..SimInputs::default() });
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.dynamics.external_altitude_target, command_parameter as i32);
    assert_eq!(player_object.dynamics.target, command_parameter as i32);
    assert_eq!(player_object.roll, 0, "command parameter byte 0 must not become cyclic roll");
    assert_eq!(sim.replay_command.map(|command| command.tag), Some(0x0d));
    assert_eq!(sim.unsupported_replay_command, None);

    let wingman_frame = crate::replay::OracleControlFrame::new([2, 0, 0, 0, 0, (0x0c << 1) | 1, 0, 0]);
    sim.step(&SimInputs { oracle_control: Some(wingman_frame), ..SimInputs::default() });
    assert_eq!(sim.replay_command.map(|command| command.tag), Some(0x0c));
    assert_eq!(sim.unsupported_replay_command, None);
    assert_eq!(sim.wingman_command_mailbox, 2, "no registered WING object has consumed the posted order");
}

#[test]
fn wingman_order_mailbox_is_object_phased_and_consumed_once() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut wingman_object = npc_helicopter(9, 0x43);
    wingman_object.behavior = Behavior::FixedWing;
    let wingman_id = sim.objects.spawn(wingman_object);
    sim.register_wingman_object(wingman_id);
    // Put the simulation in the accepting object's oracle slot phase,
    // then post command id 2. The cadence cell is mission_tick + 1 XOR
    // the object index, so a zero low-nibble quantum starts one tick
    // before the raw index equality.
    set_ground_phase(&mut sim, wingman_id.index, 0);
    let command_frame = crate::replay::OracleControlFrame::new([2, 0, 0, 0, 0, (0x0c << 1) | 1, 0, 0]);
    sim.step(&SimInputs { oracle_control: Some(command_frame), ..SimInputs::default() });
    assert_eq!(sim.wingman_command_mailbox, 0);
    assert_eq!(sim.last_wingman_command, 2);
    assert_eq!(sim.wingman_event_mailbox.bits(), 2);
    // The trigger adapter consumes it and clears DAT_0042e1bc exactly once.
    let world = SimWorld { sim: &sim };
    assert!(world.consume_wingman_event(2));
    assert_eq!(sim.wingman_event_mailbox.bits(), 0);
    assert!(!world.consume_wingman_event(2));
}

#[test]
fn embedded_wingman_rule_squaks_once_after_mailbox_consumption() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let mut wingman_object = npc_helicopter(9, 0x43);
    wingman_object.behavior = Behavior::FixedWing;
    let wingman_id = sim.objects.spawn(wingman_object);
    sim.register_wingman_object(wingman_id);
    sim.triggers = Some(TriggerRuntime::new(cg_mission::compile_embedded_wingman_alert_script().unwrap()));

    set_ground_phase(&mut sim, wingman_id.index, 0);
    let command_frame = crate::replay::OracleControlFrame::new([2, 0, 0, 0, 0, (0x0c << 1) | 1, 0, 0]);
    sim.step(&SimInputs { oracle_control: Some(command_frame), ..SimInputs::default() });
    assert_eq!(sim.wingman_event_mailbox.bits(), 2);
    while sim.tick < 32 {
        sim.step(&SimInputs::default());
    }
    sim.step(&SimInputs::default());
    let effects = sim.drain_effects();
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::PlaySound { asset, trigger: true } if asset.as_str_lossy() == "CPLT732.WAV"
        )),
        "embedded WING,2 rule emits CPLT732.WAV: {effects:?}"
    );
    assert_eq!(sim.wingman_event_mailbox.bits(), 0);

    sim.triggers.as_mut().unwrap().set_trigger_voice_active(false);
    while sim.tick < 64 {
        sim.step(&SimInputs::default());
    }
    sim.step(&SimInputs::default());
    assert!(
        sim.drain_effects().iter().all(|effect| !matches!(
            effect,
            Effect::PlaySound { asset, trigger: true } if asset.as_str_lossy() == "CPLT732.WAV"
        )),
        "the consume-once WING event never retriggers"
    );
}

#[test]
fn embedded_target_warning_reads_current_target_not_player_aircraft_state() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let mut friendly_object = ground_vehicle(9, 0xa3);
    friendly_object.x = 100 * 87_381;
    let friendly_id = sim.objects.spawn(friendly_object);
    sim.triggers = Some(TriggerRuntime::new(cg_mission::compile_embedded_wingman_alert_script().unwrap()));

    // Evaluate the initial no-target boundary first. The interpreter tail
    // caches -1 after this evaluation; assigning the target afterwards is
    // the normal acquisition-before-next-boundary case.
    sim.step(&SimInputs::default());
    assert_eq!(sim.current_target, None);
    sim.current_target = Some(friendly_id);

    while sim.tick < 255 {
        sim.step(&SimInputs::default());
        let effects = sim.drain_effects();
        assert!(
            effects.iter().all(|effect| !matches!(
                effect,
                Effect::PlaySound { asset, trigger: true }
                    if matches!(asset.as_str_lossy().as_str(), "WING056.WAV" | "WING057.WAV")
            )),
            "target warning fired before the stable-target validation boundary at tick {}: {effects:?}",
            sim.tick
        );
    }
    sim.step(&SimInputs::default());
    let effects = sim.drain_effects();
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            Effect::PlaySound { asset, trigger: true } if asset.as_str_lossy() == "WING057.WAV"
        )),
        "a stable friendly ground target fires the TGND warning: {effects:?}"
    );
    assert!(
        effects.iter().all(|effect| !matches!(
            effect,
            Effect::PlaySound { asset, trigger: true } if asset.as_str_lossy() == "WING056.WAV"
        )),
        "the player's own air/goal flag must not select the TAIR lane: {effects:?}"
    );
}

#[test]
fn replay_actuator_bits_trigger_and_absolute_weapon_class_are_direct() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player_id).unwrap();
        player_object.alt = 100 * 87_381;
        player_object.dynamics.rotor_rail = 0x4000_0000;
        player_object.dynamics.rotor_reversing = true;
        player_object.dynamics.rotor_moving = false;
    }
    let control_frame = crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 0, 0, 0x87, 0]);
    sim.tick = 7;
    sim.step(&SimInputs { oracle_control: Some(control_frame), ..SimInputs::default() });
    let player_object = sim.objects.get(player_id).unwrap();
    assert_eq!(player_object.dynamics.rotor_rail, 0x3fe0_0000, "byte6 bit 1 pulses the rotor actuator");
    assert_eq!(player_object.dynamics.gear_channel, 0x4f00_0000, "byte6 bit 0 pulses the gear actuator");
    assert_eq!(sim.stores_rail, 0x0100_0000, "byte6 bit 2 pulses the stores actuator");
    assert_eq!(sim.weapons.cannon, 498, "byte6 bit 7 is the cannon trigger-held level");
    assert!(sim.objects.iter().any(|object| object.behavior == Behavior::Bullet));
}

#[test]
fn replay_targeting_mode_bits_are_absolute_states() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    sim.tm_memory_mode = true;
    sim.tm_priority_mode = false;
    // low class 0 + priority bit: memory clears and priority sets exactly
    // from the packed byte, ignoring conflicting semantic key input.
    let priority_frame = crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 0, 0, 0, 0x80]);
    sim.step(&SimInputs {
        tm_hold: true,
        oracle_control: Some(priority_frame),
        ..SimInputs::default()
    });
    assert!(!sim.tm_memory_mode);
    assert!(sim.tm_priority_mode);

    // Later frames are absolute too: neither bit present means both modes off.
    let clear_frame = crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 0, 0, 0, 0]);
    sim.step(&SimInputs { oracle_control: Some(clear_frame), ..SimInputs::default() });
    assert!(!sim.tm_memory_mode);
    assert!(!sim.tm_priority_mode);
}

#[test]
fn replay_fire_quanta_and_weapon_class_override_live_semantic_fields() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // Class 4 (artillery) consumes exactly one quantum per dispatch
    // attempt. The recorded three low-nibble events therefore remain
    // distinguishable from the conflicting live count of nine as two.
    let replay_frame = crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 3, 0, 0, 4]);
    sim.step(&SimInputs {
        trigger: true,
        trigger_events: 9,
        weapon_select: Some(WeaponSlot::Cannon),
        oracle_control: Some(replay_frame),
        ..SimInputs::default()
    });
    assert_eq!(sim.selected_weapon, WeaponSlot::Artillery);
    assert_eq!(sim.fire_quanta, 2, "the artillery consumer removes one replay quantum");
    assert_eq!(sim.weapons.cannon, 500, "conflicting live trigger state is ignored in replay");
}
