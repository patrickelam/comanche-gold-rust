use super::*;

    #[test]
    fn windsock_chases_byte_exact_first_wind_tick() {
        let mut sim = Sim::new();
        sim.wind_segments.push(cg_mission::WindSegment {
            start: 0,
            stop: 90,
            heading: 203u32 << 0x18,
            speed: 7,
        });
        let mut windsock_object = rocket(0, 0);
        windsock_object.behavior = Behavior::Windsock;
        windsock_object.hull = 1;
        windsock_object.yaw = sim.wind.direction;
        windsock_object.rotor = cg_mission::sock_joint1_target(sim.wind.strength) as i64;
        let windsock_id = sim.objects.spawn(windsock_object);

        sim.step(&SimInputs::default());
        // First active update from reset RNG 0x5ce4dead advances to
        // 0xc9d815c2, adds jitter 2, uses gust shape 3 and noise 2:
        // strength = (3*7 + 2) >> 1 = 11.
        assert_eq!(sim.wind.rng, 0xc9d8_15c2);
        assert_eq!(sim.wind.strength, 11);
        assert_eq!(sim.wind.direction, 203u32 << 0x18);
        let windsock = sim.objects.get(windsock_id).unwrap();
        assert_eq!(windsock.yaw, cg_mission::sock_yaw_step(0, sim.wind.direction));
        assert_eq!(
            windsock.rotor as u32,
            cg_mission::sock_joint1_step(cg_mission::sock_joint1_target(0), sim.wind.strength)
        );
    }

#[test]
fn tick_advances_and_integrates() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_id = sim.player.unwrap();
    sim.objects.get_mut(player_id).unwrap().vx = 1 << 16;
    sim.step(&SimInputs::default());
    assert_eq!(sim.tick, 1);
    assert_eq!(sim.objects.get(player_id).unwrap().x, 1 << 16);
}

#[test]
fn freeze_time_truncates_behavior_vectors_to_oracle_dynamic_slots() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    sim.objects.get_mut(player).unwrap().vx = 7;
    for _ in 1..10 {
        let mut lane_filler = rocket(0, 0);
        lane_filler.behavior = Behavior::Structure;
        // The oracle has separate player/dynamic allocators. Fill the rest of
        // the 0..10 player lane explicitly so the next ordinary constructor
        // lands at mission-object slot 10.
        sim.objects.spawn_player(lane_filler);
    }
    let mut high_lane_object = rocket(0, 0);
    high_lane_object.behavior = Behavior::Structure;
    high_lane_object.vx = 11;
    let high_lane_id = sim.objects.spawn(high_lane_object);
    assert_eq!(high_lane_id.index, 10, "test object must sit outside the oracle dynamic lane");

    sim.request_universe_freeze();
    sim.step(&SimInputs::default());
    // caseD writes the count inside the object pass, after the object-entry
    // gate has already chosen this frame's full scan.
    assert_eq!(sim.universe_freeze_countdown(), 0xe10);
    assert_eq!(sim.objects.get(player).unwrap().x, 7, "slot 0 still moves on the command frame");
    assert_eq!(sim.objects.get(high_lane_id).unwrap().x, 11, "slot 10 still moves on the command frame");

    sim.step(&SimInputs::default());
    // DELIBERATE HOST DIVERGENCE: the oracle decrements the lane at every
    // object-phase entry (this assertion pinned 0xe10 - 1); this engine
    // removes the decay, so the lane is a binary state held at the oracle
    // activation value until the host cancels.
    assert_eq!(sim.universe_freeze_countdown(), 0xe10, "no decay: the lane is binary");
    assert_eq!(sim.objects.get(player).unwrap().x, 14, "slot 0 behavior still runs while frozen");
    assert_eq!(sim.objects.get(high_lane_id).unwrap().x, 11, "slot 10 behavior is skipped while frozen");

    // Zeroing the lane - the host's cancel edge - resumes the full object
    // loop in the next object phase, the same shape as the oracle's
    // count-reaching-zero transition.
    sim.cancel_universe_freeze();
    sim.step(&SimInputs::default());
    assert_eq!(sim.universe_freeze_countdown(), 0);
    assert_eq!(sim.objects.get(player).unwrap().x, 21);
    assert_eq!(sim.objects.get(high_lane_id).unwrap().x, 22);
}

#[test]
fn signature_suppression_command_applies_after_decay_boundary() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.request_signature_suppression();
    sim.step(&SimInputs::default());
    assert_eq!(sim.signature_suppression_countdown, 900);
    sim.step(&SimInputs::default());
    sim.step(&SimInputs::default());
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.signature_suppression_countdown, 900,
        "DELIBERATE HOST DIVERGENCE: the oracle's four-tick decay is removed; \
         the lane is a binary state held at the activation value"
    );
}

#[test]
fn position_integrators_canonicalize_signed_dword_boundary_crossings() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player = sim.player.unwrap();
    {
        let player_object = sim.objects.get_mut(player).unwrap();
        player_object.x = i64::from(i32::MAX) - 0x10;
        player_object.vx = 0x40;
    }

    let mut projectile = rocket(1, -0x40);
    projectile.x = i64::from(i32::MAX) - 0x10;
    projectile.vx = 0x40;
    projectile.z = i64::from(i32::MIN) + 0x10;
    projectile.alt = i64::from(i32::MAX) - 0x10;
    projectile.vy = 0x40;
    let projectile_id = sim.objects.spawn(projectile);

    sim.step(&SimInputs::default());
    let player_object = sim.objects.get(player).unwrap();
    assert_eq!(player_object.x, i64::from(i32::MIN) + 0x2f);
    assert_eq!(player_object.x, crate::object::object_position32(player_object.x));

    let projectile_object = sim.objects.get(projectile_id).unwrap();
    assert_eq!(projectile_object.x, i64::from(i32::MIN) + 0x2f);
    assert_eq!(projectile_object.z, i64::from(i32::MAX) - 0x2f);
    assert_eq!(projectile_object.alt, i64::from(i32::MIN) + 0x2f);
    for coordinate in [projectile_object.x, projectile_object.z, projectile_object.alt] {
        assert_eq!(coordinate, crate::object::object_position32(coordinate));
    }
}
