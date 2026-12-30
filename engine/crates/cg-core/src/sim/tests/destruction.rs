use super::*;

#[test]
fn blast_pulse_damages_first_object_in_cylinder_without_team_filtering() {
    let mut sim = Sim::new();
    // NUKEBOOM explosion with the byte-verified blast-pulse install:
    // template hp 3 is the payload, template rate 3 is the countdown,
    // and zero initial countdown makes the first pulse immediate.
    let mut blast_effect = rocket(0, 0);
    blast_effect.behavior = Behavior::Effect;
    blast_effect.flags = crate::weapons::EffectKind::NukeBoom.to_object_flags();
    blast_effect.hull = crate::weapons::EffectKind::NukeBoom.hit_points();
    blast_effect.damage = 1;
    blast_effect.blast_radius = 30 * 87_381;
    sim.objects.spawn(blast_effect);
    // Two victims inside the radius and one outside. The oracle scan
    // terminates on the first hit, so a pulse does not splash every
    // victim in the cylinder simultaneously.
    let mut near_victim = rocket(0, 0);
    near_victim.behavior = Behavior::Vehicle;
    near_victim.flags = 0x42;
    near_victim.x = 20 * 87_381;
    near_victim.hull = 100;
    near_victim.unit = Some(UnitRef(3));
    let near_victim_id = sim.objects.spawn(near_victim);
    let mut second_victim = rocket(0, 0);
    second_victim.behavior = Behavior::Vehicle;
    second_victim.flags = 0x42;
    second_victim.x = -20 * 87_381;
    second_victim.hull = 100;
    let second_victim_id = sim.objects.spawn(second_victim);
    let mut far_victim = rocket(0, 0);
    far_victim.behavior = Behavior::Vehicle;
    far_victim.flags = 0x42;
    far_victim.x = 60 * 87_381;
    far_victim.hull = 100;
    let far_victim_id = sim.objects.spawn(far_victim);

    sim.step(&SimInputs::default());
    let first_hull = sim.objects.get(near_victim_id).unwrap().hull;
    let second_hull = sim.objects.get(second_victim_id).unwrap().hull;
    assert_eq!(
        first_hull.min(second_hull),
        97,
        "first zero-countdown pulse applies template hp 3 inside the cylinder"
    );
    assert_eq!(first_hull.max(second_hull), 100, "only one victim is damaged per pulse");
    assert_eq!(sim.objects.get(far_victim_id).unwrap().hull, 100, "binary in/out cylinder damage");
    assert_eq!(sim.unit_attacked[3], 1, "central damage application latches the victim group's ATTA byte");

    // NUKEBOOM rate is 3 ticks: ages 2 and 3 are quiet, age 4 pulses.
    sim.step(&SimInputs::default());
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.objects.get(near_victim_id).unwrap().hull.min(sim.objects.get(second_victim_id).unwrap().hull),
        97,
        "no blast pulse before the template-rate countdown expires"
    );
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.objects.get(near_victim_id).unwrap().hull.min(sim.objects.get(second_victim_id).unwrap().hull),
        94,
        "the next pulse repeats after three ticks"
    );
}

#[test]
fn blast_pulse_preserves_owner_for_kill_attribution() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_index = sim.player.unwrap().index;
    // Keep the low-slot player outside the cylinder; the oracle blast scan
    // terminates on its first victim in object order.
    sim.objects.get_mut(sim.player.unwrap()).unwrap().x = 100 * 87_381;
    let mut blast_effect = rocket(0, 0);
    blast_effect.behavior = Behavior::Effect;
    blast_effect.flags = crate::weapons::EffectKind::NukeBoom.to_object_flags();
    blast_effect.hull = crate::weapons::EffectKind::NukeBoom.hit_points();
    blast_effect.damage = 1;
    blast_effect.blast_radius = 30 * 87_381;
    let blast_effect_id = sim.objects.spawn(blast_effect);
    sim.ordnance_owners.insert(object_key(blast_effect_id.index, blast_effect_id.generation), player_index);

    let mut victim_object = rocket(0, 0);
    victim_object.behavior = Behavior::Vehicle;
    victim_object.flags = 0x43;
    victim_object.x = 20 * 87_381;
    // NUKEBOOM payload is exactly 3. Exact-zero hull is fatal in the oracle
    // central damage body and must still carry the owner-link attribution.
    victim_object.hull = 3;
    victim_object.unit = Some(UnitRef(4));
    let victim_id = sim.objects.spawn(victim_object);

    sim.step(&SimInputs::default());
    assert_eq!(
        sim.kill_count(UnitRef(4)),
        1,
        "blast victim hull={} damage={} alive={}",
        sim.objects.get(victim_id).unwrap().hull,
        sim.objects.get(victim_id).unwrap().damage,
        sim.objects.get(victim_id).unwrap().alive
    );
    let stats = sim.local_player_kill_stats();
    assert_eq!(stats.others, 1, "owner-linked blast damage charges the firing player");
    assert_eq!(stats.neutral, 0);
}

#[test]
fn blast_pulse_does_not_reattribute_already_nonpositive_victim() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_index = sim.player.unwrap().index;
    sim.objects.get_mut(sim.player.unwrap()).unwrap().x = 100 * 87_381;
    let mut blast_effect = rocket(0, 0);
    blast_effect.behavior = Behavior::Effect;
    blast_effect.flags = crate::weapons::EffectKind::NukeBoom.to_object_flags();
    blast_effect.hull = crate::weapons::EffectKind::NukeBoom.hit_points();
    blast_effect.damage = 1;
    blast_effect.blast_radius = 30 * 87_381;
    let blast_effect_id = sim.objects.spawn(blast_effect);
    sim.ordnance_owners.insert(object_key(blast_effect_id.index, blast_effect_id.generation), player_index);

    let mut victim_object = rocket(0, 0);
    victim_object.behavior = Behavior::Vehicle;
    victim_object.flags = 0x43;
    victim_object.x = 20 * 87_381;
    victim_object.hull = 0;
    victim_object.unit = Some(UnitRef(5));
    sim.objects.spawn(victim_object);

    sim.step(&SimInputs::default());
    assert_eq!(sim.kill_count(UnitRef(5)), 1, "the already-dead victim still enters death bookkeeping");
    let stats = sim.local_player_kill_stats();
    assert_eq!(
        stats.others,
        0,
        "a nonpositive hitpoint cell is inert to later blast damage and keeps its original self/owner lane"
    );
}

#[test]
fn artillery_blast_chain_preserves_player_owner_attribution() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let player_index = sim.player.unwrap().index;
    sim.objects.get_mut(sim.player.unwrap()).unwrap().x = 500 * 87_381;

    let mut controller_object = rocket(0, 0);
    controller_object.behavior = Behavior::Effect;
    controller_object.flags = 1;
    controller_object.hull = 50;
    controller_object.vx = 1;
    controller_object.vz = 2;
    controller_object.rotor = EFFECT_ROLE_ARTILLERY_SPAWNER;
    let controller_id = sim.objects.spawn(controller_object);
    sim.ordnance_owners.insert(object_key(controller_id.index, controller_id.generation), player_index);

    sim.step(&SimInputs::default());
    let round_id = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| object.behavior == Behavior::Effect && object.rotor == EFFECT_ROLE_ARTILLERY_ROUND)
        .map(|(index, object)| ObjectId { index, generation: object.generation })
        .expect("controller expiry spawns the inbound round");
    assert_eq!(
        sim.ordnance_owners.get(&object_key(round_id.index, round_id.generation)).copied(),
        Some(player_index),
        "the invisible artillery round inherits the controller owner lane"
    );
    sim.objects.get_mut(round_id).unwrap().vx = 1;

    sim.step(&SimInputs::default());
    let blast_id = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| {
            object.behavior == Behavior::Effect
                && object.rotor == 0
                && object.damage == 1
                && object.blast_radius == BLAST_RADIUS
        })
        .map(|(index, object)| ObjectId { index, generation: object.generation })
        .expect("round expiry spawns the damaging land blast");
    assert_eq!(
        sim.ordnance_owners.get(&object_key(blast_id.index, blast_id.generation)).copied(),
        Some(player_index),
        "the visible blast inherits ownership through the delayed round"
    );

    let (blast_x, blast_z, blast_altitude) = {
        let blast = sim.objects.get(blast_id).unwrap();
        (blast.x, blast.z, blast.alt)
    };
    let mut victim_object = rocket(0, 0);
    victim_object.behavior = Behavior::Vehicle;
    victim_object.flags = 0x43;
    victim_object.x = blast_x;
    victim_object.z = blast_z;
    victim_object.alt = blast_altitude;
    victim_object.hull = 3;
    victim_object.unit = Some(UnitRef(6));
    sim.objects.spawn(victim_object);

    sim.step(&SimInputs::default());
    assert_eq!(sim.kill_count(UnitRef(6)), 1);
    assert_eq!(
        sim.local_player_kill_stats().others,
        1,
        "artillery blast damage charges the player who requested the strike"
    );
}

/// Live PUFF/CPUF body `0043915c`/`00439229`: the spawn counter seeded by
/// common construction's second master-RNG draw gates smoke-child
/// constructor `004a8993` on `type+0xb0 & counter == 0`.
#[test]
fn puff_emitter_structure_spawns_smoke_child_on_mask_cadence() {
    let mut sim = Sim::new();
    sim.wind.rng = 0x1234_5678;
    let mut emitter_object = rocket(0, 0);
    emitter_object.behavior = Behavior::Structure;
    let emitter_id = sim.objects.spawn(emitter_object);
    sim.register_object_type(emitter_id, test_registration(MoveFamily::Other, None));
    sim.configure_object_move_behavior(emitter_id, "CPUF", Some(31), None, None);
    // A counter residue not congruent to the mask low bits holds the spawn
    // until the counter wraps into the gate: seed 0 spawns first at tick 32.
    sim.seed_object_cadence_lanes(emitter_id, 0);
    for _ in 0..31 {
        sim.step(&SimInputs::default());
    }
    assert!(
        !sim.objects.iter().any(|object| object.rotor == EFFECT_ROLE_SMOKE_CHILD),
        "no smoke child before the 0x1f-masked counter reaches zero"
    );
    sim.step(&SimInputs::default());
    let smoke_child = sim
        .objects
        .iter()
        .find(|object| object.rotor == EFFECT_ROLE_SMOKE_CHILD)
        .expect("mask gate opens exactly at counter multiple of 32");
    assert_eq!(
        crate::weapons::EffectKind::from_object_flags(smoke_child.flags),
        Some(crate::weapons::EffectKind::Smoke),
        "004a8993 constructs a type-4 smoke child"
    );
    assert_eq!(
        smoke_child.blast_radius,
        SMOKE_CHILD_INITIAL_SCALE + SMOKE_CHILD_SCALE_STEP,
        "child scale lane is the 0x15555<<4 constructor payload plus its same-pass first tick"
    );
    // The child constructor's inline LCG step is the shared master stream:
    // the child's roll lane carries the draw's post-state verbatim.
    let expected_roll = {
        let mut rng_state = 0x1234_5678u32;
        let _ = cg_mission::ai::advance_oracle_rng(&mut rng_state);
        rng_state
    };
    assert_eq!(smoke_child.roll, expected_roll, "004a89db draw lands verbatim in child roll");
    // A seed residue one below the mask makes the very first verb call
    // satisfy the gate - the oracle's per-emitter random phase.
    let mut second_sim = Sim::new();
    second_sim.wind.rng = 0x1234_5678;
    let mut second_emitter_object = rocket(0, 0);
    second_emitter_object.behavior = Behavior::Structure;
    let second_emitter_id = second_sim.objects.spawn(second_emitter_object);
    second_sim.register_object_type(second_emitter_id, test_registration(MoveFamily::Other, None));
    second_sim.configure_object_move_behavior(second_emitter_id, "CPUF", Some(31), None, None);
    second_sim.seed_object_cadence_lanes(second_emitter_id, 31);
    second_sim.step(&SimInputs::default());
    assert!(
        second_sim.objects.iter().any(|object| object.rotor == EFFECT_ROLE_SMOKE_CHILD),
        "counter seed 31 makes the first verb call hit the mask gate"
    );
}

/// LOCO/BOXC `00438efa..00438f01`: a child consist car tests the parent's
/// hitpoint lane before copying its speed. A nonpositive parent lane jumps
/// to the dead tail `00439130` - master draw, `draw>>4` yaw spin - and the
/// car joins the destruction cascade, so killing the lead locomotive stops
/// the whole train instead of letting the cars run on.
#[test]
fn loco_child_cascades_into_death_when_parent_dies() {
    let mut sim = Sim::new();
    sim.wind.rng = 0x1234_5678;
    let mut car_object = rocket(0, 0);
    car_object.behavior = Behavior::Structure;
    car_object.z = 500_000;
    let car_id = sim.objects.spawn(car_object);
    sim.register_object_type(car_id, test_registration(MoveFamily::Other, None));
    sim.configure_object_move_behavior(car_id, "BOXC", Some(50), None, None);
    sim.objects.write_route_control(car_id, 0, 0x10);
    let mut head_object = rocket(0, 0);
    head_object.behavior = Behavior::Structure;
    head_object.z = 1_000_000;
    let head_id = sim.objects.spawn(head_object);
    sim.register_object_type(head_id, test_registration(MoveFamily::Other, None));
    sim.configure_object_move_behavior(head_id, "LOCO", Some(50), None, None);
    sim.objects.write_route_control(head_id, 0, 0x10);

    // Release the brake and let the consist accelerate for a while.
    sim.objects.write_route_control(head_id, 0, 0x00);
    for _ in 0..40 {
        sim.step(&SimInputs::default());
    }
    let car_z_before = sim.objects.get(car_id).unwrap().z;
    let head_z_before = sim.objects.get(head_id).unwrap().z;
    assert!(
        sim.destruction
            .get(&object_key(head_id.index, head_id.generation))
            .unwrap()
            .loco_speed
            > 0,
        "the consist is moving before the kill"
    );
    let rng_before_kill = sim.wind.rng;

    // Kill the head locomotive: the hitpoint lane goes nonpositive exactly
    // like an ordnance-damage write.
    sim.objects.get_mut(head_id).unwrap().hull = -1;
    sim.step(&SimInputs::default());

    // The dead tail consumes one master draw per dying car at its own scan
    // position - both the head's own-hitpoint tail and the child's cascade
    // tail fire on this tick.
    assert!(
        sim.wind.rng != rng_before_kill,
        "the consist dead tails consume the oracle master draw"
    );
    assert!(
        sim.objects.get(car_id).unwrap().hull <= 0,
        "the child cascades into death when its parent dies"
    );

    // Once the destruction pass retemplates the cars, the consist no longer
    // advances - the train stops rather than running on without its lead.
    // Slot access is oracle parallel-array semantics with no generation
    // validation, so only compare positions while the SAME object still
    // occupies the slot - a retired car's slot may be recycled into debris.
    let head_z_dead = sim.objects.get(head_id).unwrap().z;
    let car_z_dead = sim.objects.get(car_id).unwrap().z;
    assert!(
        head_z_before != head_z_dead || car_z_before != car_z_dead,
        "the final death-tick integration still ran before the cascade"
    );
    for _ in 0..30 {
        sim.step(&SimInputs::default());
        for (member_id, dead_z, consist_label) in
            [(head_id, head_z_dead, "head"), (car_id, car_z_dead, "car")]
        {
            if let Some(slot_object) = sim.objects.get(member_id) {
                if slot_object.generation == member_id.generation && slot_object.alive {
                    assert_eq!(
                        slot_object.z, dead_z,
                        "the dead {consist_label} no longer integrates z while it occupies its slot"
                    );
                }
            }
        }
    }
    // Neither car ever re-enters the consist scan verb - the oracle wreck
    // verb replacement is permanent even across the dead-template hitpoint
    // restoration.
    assert!(
        !sim.is_loco_scan_verb(head_id.index, head_id.generation),
        "the dead head never resumes the consist verb"
    );
    assert!(
        !sim.is_loco_scan_verb(car_id.index, car_id.generation),
        "the cascaded child never resumes the consist verb"
    );
}

/// VAPO writes countdown 1 after zeroing hull (trigger-verbs-spec). A FUNS
/// dock/bridge piece must therefore enter the zero-count kill bookkeeping
/// path instead of parking forever in its countdown phase.
#[test]
fn vaporize_arms_funs_countdown_and_completes_kill_bookkeeping() {
    let mut sim = Sim::new();
    let dock_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Funs, Some(MoveFamily::Null));
    sim.objects.get_mut(dock_id).unwrap().unit = Some(cg_mission::UnitRef(10)); // K
    let trigger_lines: Vec<String> = [
        "if",
        "time, 0",
        "then",
        "vaporize, K",
    ].iter().map(|token| token.to_string()).collect();
    sim.triggers = Some(cg_mission::TriggerRuntime::new(
        compile_section(&trigger_lines).expect("vaporize trigger compiles")
    ));

    // First step both captures the initial group census and, at the
    // post-increment 32-tick boundary, evaluates the time-zero VAPO rule.
    sim.tick = 31;
    sim.step(&SimInputs::default());

    assert_eq!(sim.objects.get(dock_id).unwrap().hull, 0);
    assert_eq!(
        sim.kill_count(cg_mission::UnitRef(10)),
        1,
        "countdown 1 reaches FUNS zero-count bookkeeping on the same tick"
    );
    assert_eq!(
        sim.objects.get(dock_id).unwrap().unit,
        Some(cg_mission::UnitRef(0x1f)),
        "kill bookkeeping detaches the victim's original mission unit"
    );
}

/// ELIM is the multi-piece dock cascade used by C3M6: one draw per
/// positive-hull group member in fixed-slot order, countdown storage in each
/// destruction lane, then ordinary family-specific death completion for the
/// whole unit - including pieces that were never lockable scan candidates.
#[test]
fn eliminate_arms_every_group_member_countdown_and_completes_unit_destruction() {
    let mut sim = Sim::new();
    sim.wind.rng = 0x5ce4_dead;
    let first_member_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Funs, Some(MoveFamily::Null));
    let second_member_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Funs, Some(MoveFamily::Null));
    for member_id in [first_member_id, second_member_id] {
        sim.objects.get_mut(member_id).unwrap().unit = Some(cg_mission::UnitRef(4)); // E
    }
    let trigger_lines: Vec<String> = [
        "if",
        "time, 0",
        "then",
        "eliminate, E",
    ].iter().map(|token| token.to_string()).collect();
    sim.triggers = Some(cg_mission::TriggerRuntime::new(
        compile_section(&trigger_lines).expect("eliminate trigger compiles")
    ));

    sim.tick = 31;
    sim.step(&SimInputs::default());
    assert!(sim.wind.rng != 0x5ce4_dead, "ELIM consumes the shared countdown draws");
    assert!(sim.kill_count(cg_mission::UnitRef(4)) < 2);

    // Even the maximum `(random & 0xff)+1` countdown completes within 256
    // destruction ticks; allow the first application tick plus that full span.
    for _ in 0..260 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(
        sim.kill_count(cg_mission::UnitRef(4)),
        2,
        "every positive-hull group member eventually reaches once-only kill bookkeeping"
    );
}

#[test]
fn kill_effect_enters_destruction_instead_of_vanishing() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let mut target_object = Object {
        generation: 0,
        alive: true,
        behavior: Behavior::Vehicle,
        unit: Some(cg_mission::UnitRef(1)),
        // Outside the player helicopter/object collision radius - the
        // elim effect alone must account for the hull transition.
        x: 60 * 87_381,
        z: 0,
        alt: 0,
        flags: 1,
        damage: 0,
        hull: 100,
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
    };
    target_object.alive = true;
    let target_id = sim.objects.spawn(target_object);
    let trigger_lines: Vec<String> = ["if", "time, 1", "then", "elim, b"]
        .iter()
        .map(|token| token.to_string())
        .collect();
    sim.triggers = Some(TriggerRuntime::new(compile_section(&trigger_lines).unwrap()));
    // Post-increment cadence: the first evaluation after `time,1`'s
    // 60-tick deadline is the step producing oracle tick 64.
    sim.tick = 63;
    sim.step(&SimInputs::default());
    // Oracle kill bookkeeping 0043a7c8 rewrites the object's mission-unit
    // byte to 0x1f after charging the kill, so the dead object is no
    // longer addressable by its original unit; use the arena id.
    let target_object = sim.objects.get(target_id).unwrap();
    assert!(target_object.alive, "vehicle death keeps the slot through the wreck transition");
    assert_eq!(target_object.hull, 0);
    assert_ne!(target_object.flags & OBJECT_DEAD_FLAG, 0, "dead-template transition began");
    assert_eq!(target_object.unit, Some(cg_mission::UnitRef(0x1f)), "oracle kill bookkeeping detaches the unit byte");
    assert_eq!(sim.kill_count(cg_mission::UnitRef(1)), 1, "once-only kill bookkeeping");
}

#[test]
fn kill_bookkeeping_uses_oracle_attribution_precedence() {
    let mut sim = Sim::new();
    spawn_player(&mut sim);
    let attacker_index = sim.player.unwrap().index as i64;
    let mut objective_lane_values = [0i32; 64];
    objective_lane_values[31] = 1;
    sim.install_objective_lanes(objective_lane_values);

    let spawn_victim = |sim: &mut Sim, unit_byte: u32, flags_byte: u32| {
        let victim_id = spawn_typed(sim, Behavior::Vehicle, MoveFamily::GroundVehicle, Some(MoveFamily::Null));
        {
            let victim_object = sim.objects.get_mut(victim_id).unwrap();
            victim_object.unit = Some(cg_mission::UnitRef(unit_byte));
            victim_object.flags = flags_byte;
            victim_object.hull = 0;
        }
        sim.fatal_damage_sources.insert(object_key(victim_id.index, victim_id.generation), attacker_index);
        victim_id
    };

    // Bit 0x20 has priority over bit 0x40 and is also the objective victim.
    let priority_victim_id = spawn_victim(&mut sim, 31, 0x63);
    // Priority bit 0x20 does not make a good-team victim an enemy target:
    // oracle classification requires bad-team bit 0x40 before testing 0x20.
    let friendly_victim_id = spawn_victim(&mut sim, 32, 0xa3);
    // Victims with neither team bit are neutral/other units.
    let neutral_victim_id = spawn_victim(&mut sim, 33, 0x03);

    sim.step(&SimInputs::default());
    assert!(sim.objects.get(priority_victim_id).unwrap().alive, "vehicle wreck transition preserves the slot");
    assert!(sim.objects.get(friendly_victim_id).unwrap().alive);
    assert!(sim.objects.get(neutral_victim_id).unwrap().alive);
    let stats = sim.local_player_kill_stats();
    assert_eq!(stats.targets, 1, "bit 0x20 charges the high-priority target lane");
    assert_eq!(stats.others, 0, "bit 0x20 precedes bad-team bit 0x40");
    assert_eq!(stats.fratricide, 1, "good-team victims charge fratricide");
    assert_eq!(stats.neutral, 1, "teamless victims charge the neutral/other-unit lane");
    assert_eq!(stats.mission_objectives, 1, "only the objective-lane victim charges mission objectives");
    assert_eq!(sim.mission_objectives_destroyed(), 1);
}

fn fatalize_through_central_damage(sim: &mut Sim, object_id: ObjectId) {
    sim.objects.get_mut(object_id).unwrap().hull = 0;
    if let Some(destruction_entry) = sim.destruction.get_mut(&object_key(object_id.index, object_id.generation)) {
        destruction_entry.death_count = 1;
    }
}

#[test]
fn vehicle_death_advances_one_type_record_spawns_ten_debris_and_activates_at_30() {
    let mut sim = Sim::new();
    let typed_id = spawn_typed(&mut sim, Behavior::Vehicle, MoveFamily::GroundVehicle, Some(MoveFamily::Null));
    sim.objects.get_mut(typed_id).unwrap().hull = 0;
    sim.step(&SimInputs::default());
    let typed_object = sim.objects.get(typed_id).unwrap();
    assert!(typed_object.alive, "vehicle slot is reused as the wreck rather than despawned");
    assert_ne!(typed_object.flags & OBJECT_DEAD_FLAG, 0, "visual type advances immediately");
    assert_eq!(sim.object_type_index(typed_id), Some(21), "one adjacent 0x100-byte type-record advance");
    assert_eq!(debris_count(&sim), VEHICLE_DEATH_DEBRIS);
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "kill bookkeeping is once-only");
    for _ in 0..29 {
        sim.step(&SimInputs::default());
    }
    assert!(sim.objects.get(typed_id).unwrap().hull <= 0, "dead template not active before count 30");
    assert_eq!(
        sim.objects
            .iter_indexed()
            .filter(|(index, object)| {
                sim.effect_role_lane.get(index).copied().unwrap_or(object.rotor)
                    == EFFECT_ROLE_SMOKE_EMITTER
            })
            .count(),
        0
    );
    sim.step(&SimInputs::default());
    let typed_object = sim.objects.get(typed_id).unwrap();
    assert_eq!(sim.objects
            .iter_indexed()
            .filter(|(index, object)| {
                sim.effect_role_lane.get(index).copied().unwrap_or(object.rotor)
                    == EFFECT_ROLE_SMOKE_EMITTER
            })
            .count(), 1,
        "count 30 constructs the independent smoke emitter before dead-template activation");
    assert_eq!(typed_object.hull, 1, "dead NULL template hp activates at death count 30");
    assert_eq!(typed_object.behavior, Behavior::Structure, "dead hulk uses inert static behavior");
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "activation does not double-count the kill");
}

#[test]
fn generic_ground_death_uses_fifteen_tick_timer_and_six_debris() {
    let mut sim = Sim::new();
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Other, None);
    sim.objects.get_mut(typed_id).unwrap().hull = 0;
    for _ in 0..GROUND_DEATH_TIMER_TICKS {
        sim.step(&SimInputs::default());
    }
    assert_eq!(debris_count(&sim), GENERIC_GROUND_DEATH_DEBRIS);
    assert!(!sim.objects.get(typed_id).unwrap().alive, "no dead template means no persistent wreck");
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1);
}

#[test]
fn airborne_aircraft_death_spawns_twelve_debris_and_land_wreck_persists() {
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: Some(Box::new(|_, _| 0)),
    });
    let typed_id = spawn_typed(&mut sim, Behavior::Helicopter, MoveFamily::Aircraft, Some(MoveFamily::Fall));
    let debris_before = sim.objects.behavior_construction_count(Behavior::Debris);
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.hull = 0;
        typed_object.alt = 40 * 87_381;
        typed_object.flags |= object_flags::AIRBORNE;
    }
    sim.step(&SimInputs::default());
    // The Live→FALL morph carries no burst; the death turn itself - the
    // FALL verb's first invocation at the wreck's next own-turn - plays
    // the entry sequence: attitude kicks straddling the eight-fragment
    // burst and the type-0xb air explosion (byte sites
    // 0x004592ce/0x0040db6f/0x00459300), with no fall integration.
    assert_eq!(debris_count(&sim), 0, "no transition-time fragment burst");
    sim.step(&SimInputs::default());
    assert_eq!(
        debris_count(&sim),
        AIRBORNE_FALL_ENTRY_DEBRIS,
        "the FALL entry turn emits the eight-fragment burst"
    );
    sim.step(&SimInputs::default());
    assert_eq!(
        debris_count(&sim),
        AIRBORNE_FALL_ENTRY_DEBRIS,
        "the wreck's first fall-integration tick emits no additional burst"
    );
    assert!(sim.objects.get(typed_id).unwrap().alive, "aircraft slot becomes the FALL wreck");
    for _ in 0..260 {
        sim.step(&SimInputs::default());
    }
    let typed_object = sim.objects.get(typed_id).unwrap();
    assert!(typed_object.alive, "land crash hulk persists");
    assert_ne!(typed_object.flags & OBJECT_DEAD_FLAG, 0);
    // §7.2: the landed hulk's y sits on the underside-adjusted surface -
    // terrain minus the dead template's negative +0x98 extent - not on the
    // raw terrain plane.
    let surface_alt = -sim
        .destruction
        .get(&object_key(typed_id.index, typed_id.generation))
        .map(|entry| entry.current_collision.lower_extent)
        .unwrap_or(0);
    assert_eq!(typed_object.alt, surface_alt, "wreck ground-aligns on the underside surface");
    assert_eq!(
        sim.objects.behavior_construction_count(Behavior::Debris) - debris_before,
        (AIRBORNE_FALL_ENTRY_DEBRIS + AIRBORNE_DEATH_DEBRIS) as u64,
        "eight fall-entry fragments plus the once-only twelve-fragment land-contact burst"
    );
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1);
}

#[test]
fn water_aircraft_wreck_sinks_and_despawns() {
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: Some(Box::new(|_, _| 0xf0)),
    });
    let typed_id = spawn_typed(&mut sim, Behavior::Helicopter, MoveFamily::Aircraft, Some(MoveFamily::Fall));
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.hull = 0;
        typed_object.alt = 40 * 87_381;
        typed_object.flags |= object_flags::AIRBORNE;
    }
    for _ in 0..180 {
        sim.step(&SimInputs::default());
    }
    assert!(
        sim.objects
            .get(typed_id)
            .map(|object| !object.alive || object.behavior != Behavior::Helicopter)
            .unwrap_or(true),
        "water wrecks sink and despawn; later constructors may reuse the oracle slot"
    );
}

#[test]
fn bust_crumble_bursts_25_debris_and_kill_credit_is_delayed() {
    let mut sim = Sim::new();
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Bust, None);
    fatalize_through_central_damage(&mut sim, typed_id);
    for _ in 0..10 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(debris_count(&sim), BUST_DEATH_DEBRIS);
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 0, "BUST credit waits for countdown -10");
    for _ in 0..10 {
        sim.step(&SimInputs::default());
    }
    assert!(!sim.objects.get(typed_id).unwrap().alive);
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "exactly one delayed BUST kill");
}

#[test]
fn funs_collapse_advances_type_at_zero_and_dead_hp_at_minus_30() {
    let mut sim = Sim::new();
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Funs, Some(MoveFamily::Null));
    fatalize_through_central_damage(&mut sim, typed_id);
    sim.step(&SimInputs::default());
    assert_eq!(debris_count(&sim), BUST_DEATH_DEBRIS, "zero countdown bursts 25 debris");
    assert_eq!(sim.object_type_index(typed_id), Some(21), "type record advances 0x100 at zero");
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "FUNS credit lands at the zero branch");
    assert!(sim.objects.get(typed_id).unwrap().alive, "the slot persists as the crumble wreck");
    for _ in 0..29 {
        sim.step(&SimInputs::default());
    }
    assert!(sim.objects.get(typed_id).unwrap().hull <= 0, "dead template hp not active before count -30");
    sim.step(&SimInputs::default());
    assert_eq!(sim.objects.get(typed_id).unwrap().hull, 1, "dead template hp activates at count -30");
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "activation does not double-count the kill");
}

#[test]
fn blast_pulses_on_dead_coll_do_not_retrigger_explosion_sounds() {
    // Oracle central damage applicator 004aa0ab writes the victim's
    // damage-countdown cell strictly inside the hitpoint-positive gate:
    // once the victim's hp cell is nonpositive the applicator is fully
    // inert. A COLL corpse that keeps absorbing artillery blast pulses
    // must therefore collapse with exactly its one zero-count explosion
    // plus the every-sixteen-countdown-step secondaries - never one
    // explosion per blast pulse.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Coll, Some(MoveFamily::Null));
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.flags = 0x23;
        typed_object.hull = 6;
    }
    // Damaging NUKEBOOM overlapping the building: payload 3 every three
    // ticks, so the building dies within the first two pulses while the
    // blast keeps pulsing the corpse for the rest of its 142-tick life.
    let mut blast_effect = rocket(0, 0);
    blast_effect.behavior = Behavior::Effect;
    blast_effect.flags = crate::weapons::EffectKind::NukeBoom.to_object_flags();
    blast_effect.hull = crate::weapons::EffectKind::NukeBoom.hit_points();
    blast_effect.damage = 1;
    blast_effect.blast_radius = 30 * 87_381;
    sim.objects.spawn(blast_effect);

    let mut explosion_sound_ticks = Vec::new();
    let mut total_explosion_sounds = 0usize;
    for _ in 0..200 {
        sim.step(&SimInputs::default());
        let flat_explosion_count = sim
            .drain_effects()
            .iter()
            .filter(|effect| {
                matches!(effect, Effect::PlaySound { asset, .. } if asset.as_str_lossy().eq_ignore_ascii_case("EXPLODE.WAV"))
            })
            .count();
        let positional_explosion_count = sim
            .drain_positional_sound_events()
            .iter()
            .filter(|event| event.spec.sound_number == 6 || event.spec.sound_number == 4)
            .count();
        if flat_explosion_count + positional_explosion_count > 0 {
            explosion_sound_ticks.push((sim.tick, flat_explosion_count + positional_explosion_count));
            total_explosion_sounds += flat_explosion_count + positional_explosion_count;
        }
    }
    println!("explosion sound ticks: {explosion_sound_ticks:?} total={total_explosion_sounds}");
    // Legitimate oracle sound events: one zero-count NUKEBOOM report plus
    // one secondary every sixteen sinking countdown steps (10-ft extent
    // at -0x3333/tick sinks for roughly 67 ticks - at most a handful).
    assert!(
        total_explosion_sounds <= 8,
        "blast pulses on the dead building must not retrigger explosion sounds: {explosion_sound_ticks:?}"
    );
}

#[test]
fn artillery_barrage_on_collapsing_base_does_not_loop_explosions() {
    // Reproduction probe using the c7m7 base's real type facts: COLL
    // buildings (BLDG2/3, HANGAR2/G) whose dead template is DEBRIS4 - a
    // NULL-verb, hp-1, collidable wreck - plus FUEL watchtowers (WTWR)
    // whose dead template DEADWTWR keeps a live BUST verb at hp 6.
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let debris4_collision = CollisionProfile::fallback(Behavior::Structure);
    let spawn_building = |sim: &mut Sim, x: i64, z: i64| {
        let typed_id = spawn_typed(sim, Behavior::Structure, MoveFamily::Coll, None);
        sim.register_object_type(
            typed_id,
            ObjectTypeRegistration {
                type_index: 20,
                family: MoveFamily::Coll,
                flags: 0x42,
                hit_points: 65,
                object_class: 0,
                dead: Some(DeadTypeRegistration {
                    type_index: 21,
                    family: MoveFamily::Null,
                    flags: 0x02,
                    hit_points: 1,
                    collision: debris4_collision,
                }),
                upper_extent: 30 * 87_381,
                collision: debris4_collision,
                body_attachments: Vec::new(),
                turret_attachments: Vec::new(),
                gun_attachments: Vec::new(),
            },
        );
        let object = sim.objects.get_mut(typed_id).unwrap();
        object.flags = 0x23;
        object.hull = 65;
        object.x = x;
        object.z = z;
    };
    for row in 0..4 {
        for col in 0..4 {
            spawn_building(
                &mut sim,
                i64::from(col - 2) * 60 * 87_381,
                i64::from(row - 2) * 60 * 87_381,
            );
        }
    }
    // Two WTWR watchtowers: FUEL live type, BUST dead type at hp 6.
    for (x, z) in [(90 * 87_381, 0), (-90 * 87_381, 0)] {
        let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Fuel, Some(MoveFamily::Bust));
        sim.objects.get_mut(typed_id).unwrap().flags = 0x23;
        sim.objects.get_mut(typed_id).unwrap().hull = 15;
        sim.objects.get_mut(typed_id).unwrap().x = x;
        sim.objects.get_mut(typed_id).unwrap().z = z;
    }
    let mut controller_object = rocket(0, 0);
    controller_object.behavior = Behavior::Effect;
    controller_object.flags = 1;
    controller_object.hull = 50;
    controller_object.vx = ARTILLERY_INITIAL_DELAY_TICKS;
    controller_object.vz = ARTILLERY_RECURRENCE_COUNT;
    controller_object.rotor = EFFECT_ROLE_ARTILLERY_SPAWNER;
    controller_object.x = 0;
    controller_object.z = 0;
    sim.objects.spawn(controller_object);

    let mut window_explosions = vec![0usize; 20];
    for window in 0..20 {
        for _ in 0..500 {
            sim.step(&SimInputs::default());
            window_explosions[window] += sim
                .drain_positional_sound_events()
                .iter()
                .filter(|event| event.spec.sound_number == 6 || event.spec.sound_number == 4)
                .count();
        }
    }
    println!("explosion windows (500 ticks each): {window_explosions:?}");
    println!("explosion sites: {:?}", sim.debug_explosion_site_counts);
    println!(
        "live structures: {}",
        sim.objects
            .iter()
            .filter(|object| object.alive && object.behavior == Behavior::Structure)
            .count()
    );
    println!(
        "live debris: {}",
        sim.objects
            .iter()
            .filter(|object| object.alive && object.behavior == Behavior::Debris)
            .count()
    );
    // The barrage itself spans roughly 480 + 50 * ~35 ticks (~2200), so
    // the last windows must be quiet once every wreck has burned out.
    assert!(
        window_explosions[15..].iter().all(|count| *count <= 40),
        "explosions must terminate after the barrage: {window_explosions:?}"
    );
}

#[test]
fn blast_cylinder_reaches_large_victim_beyond_explosion_radius() {
    // Oracle cylinder test (collision-spec §1.3): the horizontal reach
    // is the SUM of explosion and victim type +0x90 radii. A victim
    // whose center sits beyond the explosion radius but inside the sum
    // must still catch every pulse - the legacy center-distance circle
    // test silently excluded large hulls (ships hit at the edge).
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Coll, Some(MoveFamily::Null));
    // Fallback structure profile: 45-ft radii. NUKEBOOM contributes
    // ~43.3 ft, so the byte-exact reach is ~88 ft; place the victim
    // center 50 ft from the blast - inside the sum, outside the
    // explosion-only radius.
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.flags = 0x23;
        typed_object.hull = 5000;
        typed_object.x = 50 * units_per_foot;
        typed_object.z = 0;
        typed_object.alt = 0;
    }
    let mut blast_effect = rocket(0, 0);
    blast_effect.behavior = Behavior::Effect;
    blast_effect.flags = crate::weapons::EffectKind::NukeBoom.to_object_flags();
    blast_effect.hull = crate::weapons::EffectKind::NukeBoom.hit_points();
    blast_effect.damage = 1;
    blast_effect.blast_radius = 30 * units_per_foot;
    blast_effect.x = 0;
    blast_effect.z = 0;
    blast_effect.alt = 0;
    sim.objects.spawn(blast_effect);

    for _ in 0..10 {
        sim.step(&SimInputs::default());
    }
    let victim_object = sim.objects.get(typed_id).unwrap();
    assert!(
        victim_object.damage > 0,
        "blast pulses must reach a large victim beyond the explosion-only radius, damage={}",
        victim_object.damage
    );
}

#[test]
fn blast_cylinder_excludes_victim_beyond_radius_sum() {
    // Same byte-exact scan: past the sum of radii the cylinder test
    // rejects the victim outright.
    let units_per_foot = 0x15555i64;
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Coll, Some(MoveFamily::Null));
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.flags = 0x23;
        typed_object.hull = 5000;
        typed_object.x = 200 * units_per_foot;
        typed_object.z = 0;
        typed_object.alt = 0;
    }
    let mut blast_effect = rocket(0, 0);
    blast_effect.behavior = Behavior::Effect;
    blast_effect.flags = crate::weapons::EffectKind::NukeBoom.to_object_flags();
    blast_effect.hull = crate::weapons::EffectKind::NukeBoom.hit_points();
    blast_effect.damage = 1;
    blast_effect.blast_radius = 30 * units_per_foot;
    blast_effect.x = 0;
    blast_effect.z = 0;
    blast_effect.alt = 0;
    sim.objects.spawn(blast_effect);

    for _ in 0..10 {
        sim.step(&SimInputs::default());
    }
    let victim_object = sim.objects.get(typed_id).unwrap();
    assert_eq!(
        victim_object.damage, 0,
        "blast pulses must not reach a victim beyond the radius sum, damage={}",
        victim_object.damage
    );
}

#[test]
fn drop_span_falls_lands_with_twelve_then_fifteen_debris_and_despawns() {
    let mut sim = Sim::new();
    sim.flight = Some(flat_flight_services());
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Drop, None);
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.hull = 0;
        typed_object.alt = 40 * 87_381;
    }
    sim.step(&SimInputs::default());
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "DROP kill credit is immediate and once-only");
    assert!(sim.objects.get(typed_id).unwrap().alive, "the span itself integrates as a falling object");
    let mut settle_ticks = 0;
    while sim.objects.get(typed_id).unwrap().alive && settle_ticks < 900 {
        sim.step(&SimInputs::default());
        settle_ticks += 1;
    }
    assert!(!sim.objects.get(typed_id).unwrap().alive, "settled land span clears its flag byte and despawns");
    assert_eq!(
        debris_count(&sim),
        AIRBORNE_DEATH_DEBRIS + COLL_DEATH_DEBRIS,
        "first land contact bursts 12, terminal settle bursts 15"
    );
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1);
}

#[test]
fn drop_span_in_water_submerges_and_despawns_without_land_burst() {
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: Some(Box::new(|_, _| 0xf0)),
    });
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Drop, None);
    {
        let typed_object = sim.objects.get_mut(typed_id).unwrap();
        typed_object.hull = 0;
        typed_object.alt = 20 * 87_381;
    }
    let mut submerge_ticks = 0;
    while sim.objects.get(typed_id).unwrap().alive && submerge_ticks < 3000 {
        sim.step(&SimInputs::default());
        submerge_ticks += 1;
    }
    assert!(!sim.objects.get(typed_id).unwrap().alive, "water span submerges and despawns");
    assert_eq!(debris_count(&sim), 0, "the water path has no land debris bursts");
}

#[test]
fn coll_collapse_bursts_15_debris_sinks_and_is_not_permanent() {
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: Some(Box::new(|_, _| 0)),
    });
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Coll, Some(MoveFamily::Null));
    let debris_before = sim.objects.behavior_construction_count(Behavior::Debris);
    fatalize_through_central_damage(&mut sim, typed_id);
    // Central damage leaves the oracle countdown at 1, so the first COLL
    // behavior tick reaches exactly zero: kill credit, type+0x100
    // replacement, 15 debris, fire, and effect type 9 all occur here.
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.objects.behavior_construction_count(Behavior::Debris) - debris_before,
        COLL_DEATH_DEBRIS as u64,
    );
    assert_eq!(
        sim.objects.iter().filter(|object| object.behavior == Behavior::Structure).count(),
        2,
        "the adjacent-type replacement is a separate object from the sinking original"
    );
    assert!(sim.objects.get(typed_id).unwrap().alive, "rubble remains while sinking");
    assert_eq!(sim.kill_count(cg_mission::UnitRef(99)), 1, "COLL credit lands exactly at countdown zero");
    for _ in 0..120 {
        sim.step(&SimInputs::default());
    }
    // Oracle retirement only zeroes the flags byte; the freed slot can be
    // re-claimed by a later constructor within the window, and `get`
    // intentionally ignores the generation lane. Transience means the
    // original generation is gone - dead residue or a respawned slot.
    let original_gone = sim
        .objects
        .get_index(typed_id.index)
        .map(|object| object.generation != typed_id.generation || !object.alive)
        .unwrap_or(true);
    assert!(original_gone, "COLL rubble is transient");
}

#[test]
fn animated_structure_frame_advances_every_fourth_tick_and_wraps() {
    let mut sim = Sim::new();
    let object_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Other, None);
    sim.configure_object_move_behavior(object_id, "FUEL", Some(0), Some(5), Some(8));

    assert_eq!(sim.structure_animation_frame(object_id), 0);
    for step in 1..=32 {
        sim.step(&SimInputs::default());
        assert_eq!(
            sim.structure_animation_frame(object_id),
            ((step / 4) % 8) as u8,
            "frame lane after mission tick {step}"
        );
    }
}

#[test]
fn towr_topples_at_one_degree_per_tick_then_spawns_final_ten_debris() {
    assert_eq!(TOWR_TILT_PER_TICK, 0x00b6_0b60);
    assert_eq!(TOWR_TILT_CAP, 0x3c71_c6e0);
    let mut sim = Sim::new();
    sim.flight = Some(FlightServices {
        tuning: crate::config::FlightTuning::oracle(),
        sin_table: crate::flight::SinTable::new(),
        terrain_height: Box::new(|_, _| 0),
        terrain_character: Some(Box::new(|_, _| 0)),
    });
    let typed_id = spawn_typed(&mut sim, Behavior::Structure, MoveFamily::Towr, None);
    let debris_before = sim.objects.behavior_construction_count(Behavior::Debris);
    fatalize_through_central_damage(&mut sim, typed_id);
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.objects.behavior_construction_count(Behavior::Debris) - debris_before,
        TOWR_INITIAL_DEBRIS as u64,
        "zero crossing constructs four fragments"
    );
    for _ in 0..100 {
        sim.step(&SimInputs::default());
    }
    assert!(
        sim.objects
            .get(typed_id)
            .map(|object| !object.alive || object.behavior != Behavior::Structure)
            .unwrap_or(true),
        "old TOWR object is cleared at the pitch cap; later constructors may reuse its oracle slot"
    );
    assert_eq!(
        sim.objects.behavior_construction_count(Behavior::Debris) - debris_before,
        (TOWR_INITIAL_DEBRIS + TOWR_FINAL_DEBRIS) as u64,
        "the pitch cap constructs the final ten fragments even though immediate ground debris is transient"
    );
}

#[test]
fn debris_uses_oracle_hp_gravity_and_age_cap_constants() {
    assert_eq!(DEBRIS_HP, 1);
    assert_eq!(DEBRIS_GRAVITY, -1164);
    assert_eq!(DEBRIS_AGE_CAP, 600);
}

#[test]
fn wreck_smoke_emitter_produces_fourteen_scaled_children_on_exact_schedule() {
    let mut sim = Sim::new();
    let object_role = |sim: &Sim, index: u32, object: &Object| {
        sim.effect_role_lane.get(&index).copied().unwrap_or(object.rotor)
    };
    // Give the FIRE constructor a stream whose second draw has low byte
    // 0xff (lifetime 495 ticks). The emitter runs through tick 480; with
    // the oracle's fixed table a shorter random FIRE lifetime correctly
    // retires and its slot is reused by smoke children before the final
    // assertion, so the test must establish a surviving stream prefix.
    sim.wind.rng = 0x6f3f_c4c2;
    sim.spawn_fire_residue(0, 0, 0);
    for _ in 0..31 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(
        sim.objects
            .iter_indexed()
            .filter(|(index, object)| object_role(&sim, *index, object) == EFFECT_ROLE_SMOKE_CHILD)
            .count(),
        0,
        "first child is not emitted before emitter age 32"
    );
    sim.step(&SimInputs::default());
    assert_eq!(
        sim.objects
            .iter_indexed()
            .filter(|(index, object)| object_role(&sim, *index, object) == EFFECT_ROLE_SMOKE_CHILD)
            .count(),
        1,
        "first child appears exactly at emitter age 32"
    );
    let (scale_before, alt_before) = sim
        .objects
        .iter_indexed()
        .find(|(index, object)| object_role(&sim, *index, object) == EFFECT_ROLE_SMOKE_CHILD)
        .map(|(_, object)| (object.blast_radius, object.alt))
        .unwrap();
    // The child's constructor runs inside the emitter's ascending-scan turn;
    // claiming a higher slot makes it visible to the same pass, so it arrives
    // already carrying its first SMOKE_CHILD tick (one scale step applied).
    assert_eq!(
        scale_before,
        SMOKE_CHILD_INITIAL_SCALE + SMOKE_CHILD_SCALE_STEP,
        "smoke child initial scale is 0x155550 plus its same-pass first tick"
    );
    sim.step(&SimInputs::default());
    let smoke_child = sim
        .objects
        .iter_indexed()
        .find(|(index, object)| object_role(&sim, *index, object) == EFFECT_ROLE_SMOKE_CHILD)
        .map(|(_, object)| object)
        .unwrap();
    assert_eq!(smoke_child.blast_radius, scale_before + SMOKE_CHILD_SCALE_STEP);
    assert_eq!(smoke_child.alt, alt_before + SMOKE_CHILD_RISE_STEP);
    for _ in 33..=448 {
        sim.step(&SimInputs::default());
    }
    assert_eq!(
        sim.objects
            .iter_indexed()
            .filter(|(index, object)| object_role(&sim, *index, object) == EFFECT_ROLE_SMOKE_CHILD)
            .count(),
        14,
        "ages 32..448 in 32-tick steps produce exactly fourteen children"
    );
    for _ in 449..=480 {
        sim.step(&SimInputs::default());
    }
    // Residue-honest constructors keep the role tag in `effect_role_lane`
    // rather than the exported `rotor` spin lane.
    assert!(
        !sim.objects
            .iter_indexed()
            .any(|(index, object)| object_role(&sim, index, object) == EFFECT_ROLE_SMOKE_EMITTER && object.alive),
        "the invisible emitter retires at age 480"
    );
    let fire_object = sim
        .objects
        .iter_indexed()
        .find(|(index, object)| object_role(&sim, *index, object) == EFFECT_ROLE_FIRE)
        .map(|(_, object)| object);
    assert!(
        fire_object.is_some(),
        "the separate persistent FIRE object uses its own scale/lifetime"
    );
    assert_eq!(
        fire_object.unwrap().blast_radius,
        FIRE_SCALE,
        "persistent fire scale is 0x15555, sixteen times smaller than child smoke"
    );
}

#[test]
fn persistent_fire_lifecycle_retires_at_randomized_oracle_lifetime() {
    let mut sim = Sim::new();
    sim.wind.rng = 0x6f3f_c4c2;
    sim.spawn_persistent_fire_or_water(0, 0, 0);
    let fire_index = sim
        .objects
        .iter_indexed()
        .find(|(index, object)| {
            sim.effect_role_lane.get(index).copied().unwrap_or(object.rotor) == EFFECT_ROLE_FIRE
        })
        .map(|(index, _)| index)
        .expect("land construction creates a persistent FIRE object");
    assert_eq!(
        sim.fire_life_lane.get(&fire_index).copied(),
        Some(495),
        "the seeded stream selects the maximum 495-tick oracle lifetime"
    );
    for _ in 0..600 {
        sim.step(&SimInputs::default());
    }
    assert!(
        !sim.objects.iter_indexed().any(|(index, object)| {
            object.alive
                && sim.effect_role_lane.get(&index).copied().unwrap_or(object.rotor)
                    == EFFECT_ROLE_FIRE
        }),
        "the FIRE countdown terminates instead of looping forever"
    );
}
