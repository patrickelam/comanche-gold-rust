use super::*;

// ---- helicopter/object collision tests (collision spec §4.2/§4.3)

#[test]
fn object_impact_damages_player_and_victim_by_two_on_cadence() {
    // Collision spec §4.3: damage is fixed at 2 hull per pulse, gated
    // by pen >= victim_radius/2 AND mission_tick & 3 == 0.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // structure two feet to +x of the player - deep inside both radii
    sim.objects.spawn(building(2 * 87_381, 0));
    // caseD only runs the object sweep from its airborne arm - a hull
    // whose underside sits on the contact plane never reaches the
    // query - so the subject starts above the gear-offset plane and
    // gravity carries it through the response region.
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt = 20 * 87_381;
    }
    // The oracle object-phase master tick is post-increment, so the
    // first divisible-by-four pulse occurs on this sim's fourth step.
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.hull, 498, "fixed 2-hull object-impact pulse");
    let structure_object = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Structure)
        .unwrap();
    assert_eq!(structure_object.hull, 98, "victim is damaged with payload 2");
}

#[test]
fn object_impact_applies_horizontal_momentum_pushback() {
    // Collision spec §4.3: impulse proportional to (2*pen)>>10 applied
    // through the collision bearing - pushing the helicopter AWAY from
    // the victim horizontally. No vertical impulse exists in the block.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    sim.objects.spawn(building(2 * 87_381, 0));
    // Airborne subject - the object sweep lives in caseD's airborne arm.
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt = 20 * 87_381;
    }
    let alt_before_step = {
        sim.step(&SimInputs::default());
        let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
        (player_object.alt, player_object.vy)
    };
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert!(
        player_object.vx < 0,
        "pushback must drive the player away from the +x building: vx={}",
        player_object.vx
    );
    assert_eq!(
        player_object.vy, alt_before_step.1,
        "no vertical impulse in the object-collision block"
    );
}

#[test]
fn object_impulse_scales_with_penetration_shifted_ten() {
    // The byte-verified impulse is pen>>>10, with penetration doubled
    // only on damage-pulse ticks, through the bearing sine/cosine raw
    // imul tail. For a due-east victim the push is pure -x; compare two
    // penetration depths for monotonic scaling.
    let mut pushback_velocities = Vec::new();
    for victim_gap in [0i64, 0x4000] {
        let mut sim = Sim::new();
        sim.flight = Some(flat_flight_services());
        spawn_player(&mut sim);
        // move the contact edge: nearer victim = deeper penetration
        sim.objects.spawn(building(2 * 87_381 - victim_gap, 0));
        if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
            player_object.alt = 20 * 87_381;
        }
        sim.step(&SimInputs::default());
        pushback_velocities.push(sim.objects.get(sim.player.unwrap()).unwrap().vx);
    }
    assert!(
        pushback_velocities[1] < pushback_velocities[0],
        "deeper penetration must push harder: {pushback_velocities:?}"
    );
    assert!(pushback_velocities[0] < 0, "any contact pushes away from +x victim");
}

#[test]
fn collisions_off_disables_object_damage_and_impulse() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    sim.collisions_enabled = false;
    spawn_player(&mut sim);
    sim.objects.spawn(building(2 * 87_381, 0));
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.hull, 500, "collisions-off: no object damage");
    assert_eq!(player_object.vx, 0, "collisions-off: no pushback impulse");
    let structure_object = sim
        .objects
        .iter()
        .find(|object| object.behavior == Behavior::Structure)
        .unwrap();
    assert_eq!(structure_object.hull, 100, "collisions-off: victim untouched");
}

#[test]
fn npc_helicopter_is_never_a_collision_scan_subject() {
    // Byte-verified (WC3.EXE e8 call-site sweep): the object-neighbor
    // collision scan 0044fccd is dispatched as a behavior verb only by
    // caseD (004ac502) - no call site exists in the NPC HELO behavior
    // region - so a parked NPC hull overlapping an object keeps vx/vz
    // at zero, while a player-lane helicopter in the identical overlap
    // takes the momentum impulse. NPC hulls remain valid victims; this
    // pins the subject side of the filter.
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    let mut parked_helicopter = npc_helicopter(3, 0x23);
    parked_helicopter.dynamics.rotor_moving = false;
    parked_helicopter.dynamics.rotor_rail = 0;
    let npc_helicopter_id = sim.objects.spawn(parked_helicopter);
    // Structure two feet to +x - deep inside both collision radii.
    sim.objects.spawn(building(2 * units_per_foot, 0));
    sim.resolve_helicopter_object_collisions(None, None, None, true);
    let npc_object = sim.objects.get(npc_helicopter_id).unwrap();
    assert_eq!(npc_object.vx, 0, "NPC hull is never a scan subject: vx={}", npc_object.vx);
    assert_eq!(npc_object.vz, 0, "NPC hull is never a scan subject: vz={}", npc_object.vz);

    let mut sim = Sim::new();
    spawn_player(&mut sim);
    sim.objects.spawn(building(2 * units_per_foot, 0));
    sim.resolve_helicopter_object_collisions(sim.player, None, None, true);
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert!(
        player_object.vx < 0,
        "player-lane helicopter in the same overlap is pushed: vx={}",
        player_object.vx
    );
}

#[test]
fn noncollidable_object_is_not_a_helicopter_collision_victim() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    let mut object = building(2 * 87_381, 0);
    object.flags = 0x21;
    sim.objects.spawn(object);
    for _ in 0..8 {
        sim.step(&SimInputs::default());
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.hull, 500);
    assert_eq!(player_object.vx, 0);
    assert_eq!(player_object.vz, 0);
}

#[test]
fn flying_above_victim_top_is_not_a_collision() {
    // Vertical gate: a helicopter whose underside is above the victim's
    // cylinder top is flying over the building - no contact.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // structure fallback upper extent 45ft; with deployed gear the
    // helicopter underside is about 10.8ft below its origin (aa348).
    sim.objects.spawn(building(2 * 87_381, 0));
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt = 65 * 87_381; // underside remains above the victim top after this tick's integration
    }
    sim.step(&SimInputs::default());
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.hull, 500, "no contact while overflying the top");
}

fn spawn_profiled_structure(
    sim: &mut Sim,
    structure_altitude: i64,
    collision_profile: CollisionProfile,
) -> ObjectId {
    let mut structure_object = building(0, 0);
    structure_object.alt = structure_altitude;
    let structure_id = sim.objects.spawn(structure_object);
    let mut structure_registration = test_registration(MoveFamily::Other, None);
    structure_registration.collision = collision_profile;
    structure_registration.upper_extent = collision_profile.upper_extent;
    sim.register_object_type(structure_id, structure_registration);
    structure_id
}

#[test]
fn landable_deck_contact_seats_helicopter_without_damage() {
    // Collision spec §4.2: a victim with the .AI Landable bit 0x08 is a
    // landing surface when the helicopter is well inside its horizontal
    // radius (octagonal distance + 0x3ffff vs type+0x90). Contact sets
    // the helicopter onto the object top with the support's velocity
    // instead of the crash path's pushback and fixed damage.
    let units_per_foot = 0x15555i64;
    let pad_collision_profile = CollisionProfile {
        coarse_radius: 50 * units_per_foot,
        horizontal_radius: 50 * units_per_foot,
        lower_extent: -2 * units_per_foot,
        upper_extent: 2 * units_per_foot,
        half_length: 50 * units_per_foot,
        half_width: 50 * units_per_foot,
    };
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    // FARP-style pad directly below the player, deck top 2ft above the
    // terrain datum. The player starts 30ft up and settles down.
    let pad_id = spawn_profiled_structure(&mut sim, 0, pad_collision_profile);
    if let Some(pad_object) = sim.objects.get_mut(pad_id) {
        pad_object.flags |= object_flags::LANDABLE;
    }
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt = 30 * units_per_foot;
    }
    let deck_top_altitude = 2 * units_per_foot;
    let mut settled_altitude = None;
    for _ in 0..600 {
        sim.step(&SimInputs::default());
        let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
        if player_object.vy == 0 && player_object.alt > units_per_foot {
            settled_altitude = Some(player_object.alt);
            break;
        }
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.hull, 500, "deck landing is not a crash");
    let settled_altitude = settled_altitude.expect("helicopter settles on the deck");
    // underside (alt + gear_offset) rests exactly on the deck top plane.
    let gear_offset_units = player_object.dynamics.gear_offset as i64;
    assert_eq!(
        settled_altitude + gear_offset_units,
        deck_top_altitude,
        "underside seated on the deck plane"
    );
}

fn seat_player_on_class6_pad(sim: &mut Sim, horizontal_offset: i64) -> CollisionProfile {
    let units_per_foot = 0x15555i64;
    sim.flight = Some(flat_flight_services());
    let pad_collision_profile = CollisionProfile {
        coarse_radius: 50 * units_per_foot,
        horizontal_radius: 50 * units_per_foot,
        lower_extent: -2 * units_per_foot,
        upper_extent: 2 * units_per_foot,
        half_length: 50 * units_per_foot,
        half_width: 50 * units_per_foot,
    };
    spawn_player(sim);
    let pad_id = spawn_profiled_structure(sim, 0, pad_collision_profile);
    if let Some(pad_object) = sim.objects.get_mut(pad_id) {
        pad_object.flags |= object_flags::LANDABLE;
    }
    let pad_generation = sim.objects.get(pad_id).unwrap().generation;
    sim.destruction
        .get_mut(&object_key(pad_id.index, pad_generation))
        .unwrap()
        .registration
        .object_class = 6;
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.x = horizontal_offset;
        player_object.alt = 2 * units_per_foot - player_object.dynamics.gear_offset as i64;
    }
    pad_collision_profile
}

#[test]
fn class6_landing_support_rearms_one_family_on_eighth_master_tick() {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    seat_player_on_class6_pad(&mut sim, 10 * units_per_foot);
    sim.weapon_capacity = WeaponStores::default();
    sim.weapons.cannon = 495;
    sim.weapons.rockets = 0;
    sim.tick = 7; // object phase uses oracle master tick self.tick + 1
    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.cannon, 500, "+10 clamps to the cannon dword cap");
    assert_eq!(sim.weapons.rockets, 0, "at most one family is serviced");
    assert!(sim.rearm_service_pulse, "accepted service emits the oracle warnlock feedback pulse");
}

#[test]
fn farp_liftoff_escapes_deck_with_positive_lift() {
    // Oracle seating ordering: the seat writes land inside caseD
    // BEFORE position integration, so a tick whose lift term turns
    // vertical velocity positive integrates upward past the deck and
    // the contact breaks. The deferred-write host must reproduce that
    // end-of-tick state - a hard altitude pin reseats every tick and
    // strands the helicopter on the pad permanently.
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    seat_player_on_class6_pad(&mut sim, 0);
    // Pre-spool the rotor to simulate a pilot who flew in, landed on
    // the pad, and is now trying to depart again. rotor_out is the
    // latched output recomputed from rotor_rail every 8 ticks, so the
    // rail itself must be preset.
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.dynamics.rotor_rail = 0x4000_0000;
        player_object.dynamics.rotor_out = 0x4000_0000;
    }
    let input = SimInputs {
        flight: crate::flight::FlightInput {
            collective: 1024,
            ..Default::default()
        },
        ..Default::default()
    };
    let pad_altitude = sim.objects.get(sim.player.unwrap()).unwrap().alt;
    for _ in 0..40 {
        sim.step(&input);
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert!(
        player_object.alt > pad_altitude + 4 * units_per_foot,
        "liftoff from the pad should gain altitude, alt={} ({:.2}ft) pad={} ({:.2}ft)",
        player_object.alt,
        player_object.alt as f64 / units_per_foot as f64,
        pad_altitude,
        pad_altitude as f64 / units_per_foot as f64
    );
}

#[test]
fn farp_seat_holds_without_lift() {
    // The clamp is a floor, not a release: with the rotor spooled
    // down the helicopter stays seated on the pad.
    let mut sim = Sim::new();
    seat_player_on_class6_pad(&mut sim, 0);
    let pad_altitude = sim.objects.get(sim.player.unwrap()).unwrap().alt;
    let input = SimInputs::default();
    for _ in 0..40 {
        sim.step(&input);
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(
        player_object.alt, pad_altitude,
        "without lift the helicopter must remain seated at the pad altitude"
    );
}

#[test]
fn farp_rearm_requires_seating_class6_and_tick_cadence() {
    let mut sim = Sim::new();
    seat_player_on_class6_pad(&mut sim, 0);
    sim.weapon_capacity = WeaponStores::default();
    sim.weapons.cannon = 490;
    sim.tick = 0;
    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.cannon, 490, "no service away from the every-eighth-tick cadence");
    assert!(!sim.rearm_service_pulse);
    sim.tick = 7;
    sim.step(&SimInputs::default());
    assert_eq!(sim.weapons.cannon, 500, "the same seated contact services on the cadence");

    let mut wrong_class_sim = Sim::new();
    seat_player_on_class6_pad(&mut wrong_class_sim, 0);
    let pad_index = wrong_class_sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Structure)
        .map(|(index, _)| index)
        .unwrap();
    let pad_generation = wrong_class_sim.objects.get_index(pad_index).unwrap().generation;
    wrong_class_sim
        .destruction
        .get_mut(&object_key(pad_index, pad_generation))
        .unwrap()
        .registration
        .object_class = 5;
    wrong_class_sim.weapon_capacity = WeaponStores::default();
    wrong_class_sim.weapons.cannon = 490;
    wrong_class_sim.tick = 7;
    wrong_class_sim.step(&SimInputs::default());
    assert_eq!(wrong_class_sim.weapons.cannon, 490, "class-5 landable objects do not resupply");
    assert!(!wrong_class_sim.rearm_service_pulse);
}

#[test]
fn landing_cue_records_octagonal_distance_and_inset_radius() {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    let pad_collision_profile = seat_player_on_class6_pad(&mut sim, 10 * units_per_foot);
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt += units_per_foot; // gear underside strictly above the deck: the caseD cue branch
    }
    sim.step(&SimInputs::default());
    let cue_state = sim.landing_cue.expect("above-deck landable scan hit exposes cue state");
    assert_eq!(cue_state.horizontal_distance, (10 * units_per_foot) as u32);
    assert_eq!(cue_state.effective_radius, (pad_collision_profile.horizontal_radius - 0x3ffff) as u32);
    assert!(cue_state.horizontal_distance < cue_state.effective_radius);
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.x, 10 * units_per_foot - 0x1112, "positive-x offset steps back toward deck centre");
    assert_eq!(player_object.z, 0x1111, "zero delta uses the positive sign-selected oracle step");

    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt = 2 * units_per_foot - player_object.dynamics.gear_offset as i64;
        player_object.vy = 0;
    }
    sim.step(&SimInputs::default());
    assert!(sim.landing_cue.is_none(), "the circle disappears once the deck seats the contact");
}

#[test]
fn replay_hover_hold_bit_overrides_easy_mode_landing_assist() {
    let units_per_foot = 0x15555i64;
    let control_frame = |byte6_flags: u8| {
        crate::replay::OracleControlFrame::new([0, 0, 0, 0x80, 0, 0, byte6_flags, 0])
    };

    let mut assist_off_sim = Sim::new();
    seat_player_on_class6_pad(&mut assist_off_sim, 10 * units_per_foot);
    if let Some(player_object) = assist_off_sim.player.and_then(|player_id| assist_off_sim.objects.get_mut(player_id)) {
        player_object.alt += units_per_foot;
    }
    assist_off_sim.step(&SimInputs { oracle_control: Some(control_frame(0)), ..SimInputs::default() });
    assert!(assist_off_sim.landing_cue.is_none(), "clear recorded byte6 bit 0x40 disables hover-hold even in Easy mode");

    let mut assist_on_sim = Sim::new();
    seat_player_on_class6_pad(&mut assist_on_sim, 10 * units_per_foot);
    if let Some(player_object) = assist_on_sim.player.and_then(|player_id| assist_on_sim.objects.get_mut(player_id)) {
        player_object.alt += units_per_foot;
    }
    assist_on_sim.step(&SimInputs { oracle_control: Some(control_frame(0x40)), ..SimInputs::default() });
    assert!(assist_on_sim.landing_cue.is_some(), "set recorded byte6 bit 0x40 enables the landing cue/centring path");
}

#[test]
fn multiplayer_landing_cues_are_lane_resolved() {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    seat_player_on_class6_pad(&mut sim, 10 * units_per_foot);
    let first_player = sim.player.unwrap();
    spawn_player(&mut sim);
    let second_player = sim.player.unwrap();
    sim.init_player_slots(&[first_player, second_player], 0);
    for (player_id, x) in [(first_player, -30 * units_per_foot), (second_player, 30 * units_per_foot)] {
        if let Some(player_object) = sim.objects.get_mut(player_id) {
            player_object.x = x;
            player_object.alt = 3 * units_per_foot - player_object.dynamics.gear_offset as i64;
        }
    }
    let hover_control = [0, 0, 0, 0x80, 0, 0, 0x40, 0];
    sim.step_multiplayer(&[hover_control, hover_control]);
    let first_cue = sim.player_slot_landing_cue(0).expect("slot 0 above-deck cue");
    let second_cue = sim.player_slot_landing_cue(1).expect("slot 1 above-deck cue");
    assert!(
        (i64::from(first_cue.horizontal_distance) - 30 * units_per_foot).abs() <= 1,
        "slot 0 cue uses the scan distance: {}",
        first_cue.horizontal_distance
    );
    assert!(
        (i64::from(second_cue.horizontal_distance) - 30 * units_per_foot).abs() <= 1,
        "slot 1 cue uses the scan distance: {}",
        second_cue.horizontal_distance
    );
    assert_eq!(first_cue.effective_radius, second_cue.effective_radius);
    assert_eq!(sim.landing_cue, Some(first_cue), "the legacy scalar remains the local lane's cue");
}

#[test]
fn multiplayer_farp_service_pulse_is_lane_resolved() {
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    seat_player_on_class6_pad(&mut sim, 0);
    let first_player = sim.player.unwrap();
    spawn_player(&mut sim);
    let second_player = sim.player.unwrap();
    sim.init_player_slots(&[first_player, second_player], 0);
    for (player_id, x) in [(first_player, -30 * units_per_foot), (second_player, 30 * units_per_foot)] {
        if let Some(player_object) = sim.objects.get_mut(player_id) {
            player_object.x = x;
            player_object.alt = 2 * units_per_foot - player_object.dynamics.gear_offset as i64;
        }
    }
    sim.weapon_capacity = WeaponStores::default();
    for lane in &mut sim.player_slots {
        lane.weapon_capacity = WeaponStores::default();
        lane.weapons = WeaponStores::default();
        lane.weapons.cannon = 495;
    }
    sim.player_slots[0].weapon_capacity.cannon = 498;
    sim.tick = 7; // slot 0 satisfies the every-eighth-tick cadence; slot 1 does not
    let neutral_control = [0, 0, 0, 0x80, 0, 0, 0, 0];
    sim.step_multiplayer(&[neutral_control, neutral_control]);
    assert_eq!(
        sim.player_slots[0].weapons.cannon, 498,
        "slot 0 service clamps to that lane's capacity rather than the local workspace cap"
    );
    assert_eq!(sim.player_slots[1].weapons.cannon, 495, "slot 1 is not on this tick's cadence");
    assert!(sim.player_slot_rearm_service_pulse(0), "slot 0 exposes the presentation pulse");
    assert!(!sim.player_slot_rearm_service_pulse(1), "slot 1 does not share slot 0's pulse");
}

#[test]
fn non_landable_deck_contact_still_crashes() {
    // The same geometry without the Landable bit is the crash path:
    // fixed damage pulse, no seating.
    let units_per_foot = 0x15555i64;
    let pad_collision_profile = CollisionProfile {
        coarse_radius: 50 * units_per_foot,
        horizontal_radius: 50 * units_per_foot,
        lower_extent: -2 * units_per_foot,
        upper_extent: 2 * units_per_foot,
        half_length: 50 * units_per_foot,
        half_width: 50 * units_per_foot,
    };
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    spawn_profiled_structure(&mut sim, 0, pad_collision_profile);
    // Above the ~10.8ft gear-offset contact plane the airborne arm runs
    // the object sweep; the underside still sits below the 2ft deck top,
    // so the crash path (not the deck cue) fires.
    if let Some(player_object) = sim.player.and_then(|player_id| sim.objects.get_mut(player_id)) {
        player_object.alt = 12 * units_per_foot;
    }
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    let player_object = sim.objects.get(sim.player.unwrap()).unwrap();
    assert_eq!(player_object.hull, 498, "unlandable surface impact damages");
}

#[test]
fn bridge_lower_extent_permits_deck_gap_but_deck_height_collides() {
    // Regression for the C1M1 bridge shape: collision is a finite
    // type+0x98/+0x9c vertical interval, not the prototype top-only gate
    // extending downward forever. The profile below models a deck origin
    // 100ft up with underside 20ft below it and a small positive top.
    let units_per_foot = 0x15555i64;
    let bridge_collision_profile = CollisionProfile {
        coarse_radius: 100 * units_per_foot,
        horizontal_radius: 100 * units_per_foot,
        lower_extent: -20 * units_per_foot,
        upper_extent: 5 * units_per_foot,
        half_length: 100 * units_per_foot,
        half_width: 100 * units_per_foot,
    };

    // Player origin 60ft: helicopter top (fallback +12ft) is below the
    // 80ft underside of the deck interval, so the gap pass is clean.
    let mut under_deck_sim = Sim::new();
    under_deck_sim.flight = Some(flat_flight_services());
    spawn_player(&mut under_deck_sim);
    under_deck_sim.objects.get_mut(under_deck_sim.player.unwrap()).unwrap().alt = 60 * units_per_foot;
    spawn_profiled_structure(&mut under_deck_sim, 100 * units_per_foot, bridge_collision_profile);
    under_deck_sim.step(&SimInputs::default());
    assert_eq!(
        under_deck_sim.objects.get(under_deck_sim.player.unwrap()).unwrap().hull,
        500,
        "finite lower extent leaves the deck-gap volume open"
    );

    // Player origin 90ft: the airframe interval overlaps the deck/pillar
    // interval and the same horizontal position is a damaging impact.
    let mut deck_overlap_sim = Sim::new();
    deck_overlap_sim.flight = Some(flat_flight_services());
    spawn_player(&mut deck_overlap_sim);
    deck_overlap_sim.objects.get_mut(deck_overlap_sim.player.unwrap()).unwrap().alt = 90 * units_per_foot;
    spawn_profiled_structure(&mut deck_overlap_sim, 100 * units_per_foot, bridge_collision_profile);
    for _ in 0..4 {
        deck_overlap_sim.step(&SimInputs::default());
    }
    assert_eq!(
        deck_overlap_sim.objects.get(deck_overlap_sim.player.unwrap()).unwrap().hull,
        498,
        "overlapping the bridge vertical interval still impacts"
    );
}

#[test]
fn player_death_sets_mission_lost() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    sim.objects.get_mut(sim.player.unwrap()).unwrap().hull = 0;
    sim.step(&SimInputs::default());
    assert_eq!(sim.mission_state, 3, "player hull reaching zero loses the mission");
}

#[test]
fn player_survival_keeps_mission_running() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    spawn_player(&mut sim);
    for _ in 0..4 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(sim.mission_state, 0);
}
