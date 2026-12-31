use super::*;

#[test]
fn c1m2_and_c1m4_target_warnings_stay_silent_without_target_input() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    for mission_stem in ["C1M2", "C1M4"] {
        let Ok(file) = std::fs::File::open(&archive) else {
            eprintln!("skipping: {} not present", archive.display());
            return;
        };
        let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
        let (mut session, _palette) =
            build_mission_session_sized(&mut assets, mission_stem, 32, 20);
        let mut trigger_sounds = Vec::new();
        for _ in 0..256 {
            session.step_simulation(&cg_core::SimInputs::default());
            let mut voice_used = false;
            for effect in session.sim.drain_effects() {
                if let cg_mission::Effect::PlaySound {
                    asset,
                    trigger: true,
                } = effect
                {
                    trigger_sounds.push(asset.as_str_lossy());
                    voice_used = true;
                }
            }
            if voice_used {
                // Keep the shared oracle voice available in this input-free
                // probe so a later warning cannot be masked by arbitration.
                if let Some(triggers) = session.sim.triggers.as_mut() {
                    triggers.trigger_sound_unplayed();
                }
            }
        }
        assert!(
            !trigger_sounds
                .iter()
                .any(|name| matches!(name.as_str(), "WING056.WAV" | "WING057.WAV")),
            "{mission_stem} emitted a target-class warning with no target input: {trigger_sounds:?}"
        );
    }
}

#[test]
fn c2m7_cannon_only_ground_vehicle_does_not_voice_missile_exhaustion_warnings() {
    let Some(mut assets) = regression_asset_vfs() else {
        return;
    };
    let platform = cg_core::PlayerPlatform::Ground(
        cg_vehicles::resolve_profile("m1a2").expect("m1a2 roster profile"),
    );
    let (mut session, _palette) = crate::mission_setup::build_mission_session_with_platform(
        &mut assets,
        "C2M7",
        32,
        20,
        None,
        platform,
    );
    let mut trigger_sounds = Vec::new();
    for _ in 0..1024 {
        session.step_simulation(&cg_core::SimInputs::default());
        let mut voice_used = false;
        for effect in session.sim.drain_effects() {
            if let cg_mission::Effect::PlaySound {
                asset,
                trigger: true,
            } = effect
            {
                trigger_sounds.push(asset.as_str_lossy());
                voice_used = true;
            }
        }
        if voice_used {
            // Keep the shared oracle voice available in this input-free probe
            // so every rule that incorrectly thinks it is eligible is visible
            // instead of being hidden behind the first arbitration winner.
            if let Some(triggers) = session.sim.triggers.as_mut() {
                triggers.trigger_sound_unplayed();
            }
        }
    }
    assert!(
        !trigger_sounds.iter().any(|name| matches!(
            name.as_str(),
            "CPLT056.WAV"
                | "CPLT057.WAV"
                | "CPLT059.WAV"
                | "CPLT061.WAV"
                | "CPLT062.WAV"
                | "CPLT063.WAV"
        )),
        "C2M7 emitted missile-ammunition exhaustion warnings for a cannon-only ground vehicle: {trigger_sounds:?}"
    );
}

#[test]
fn c1m4_dead_replacement_templates_cover_bmp_and_hangar_types() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (terrain, palette, mission) =
        load_mission_and_terrain(&mut assets, "C1M4").expect("C1M4 mission and terrain load");
    let mut sim = cg_core::Sim::new();
    let (_bindings, dead_templates, _startpos) = spawn_mission_objects(
        &mut assets,
        "C1M4",
        mission.as_ref(),
        &mut sim,
        &terrain,
        &palette,
    );
    // C1M4's adjacent live/dead type-list pairs are BMP-2/DEADBMP2 at
    // 17/18 and the three hangar variants/DEADBLDG at 21/22, 23/24,
    // and 25/26. COLL/TIPS construct these entries as separate dynamic
    // replacement objects, so the host needs type-level templates even
    // though none of the dead types has a POS placement of its own.
    for dead_type in [18u32, 22, 24, 26] {
        let template = dead_templates
            .get(&dead_type)
            .unwrap_or_else(|| panic!("missing replacement template for C1M4 type {dead_type}"));
        assert!(
            !template.parts.is_empty(),
            "replacement template for C1M4 type {dead_type} has no renderable plot parts",
        );
    }
}

#[test]
fn c1m4_hangar_coll_replacement_receives_a_visible_dead_binding() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M4", 32, 20);
    let original = session
        .object_models
        .iter()
        .find(|binding| matches!(binding.type_index, 21 | 23 | 25))
        .map(|binding| (binding.id, binding.type_index))
        .expect("C1M4 hangar binding present");
    let expected_dead_type = original.1 + 1;
    // Direct hull writes intentionally do not arm the oracle countdown;
    // weapon damage does. Put one high-payload projectile inside the
    // hangar collision hull so the normal impact path both kills it and
    // forces the countdown cell whose exactly-zero transition constructs
    // the COLL replacement.
    let source = session.sim.objects.get(original.0).unwrap();
    let (x, z, alt) = (source.x, source.z, source.alt);
    let mut projectile = test_object(cg_core::object::Behavior::Projectile);
    projectile.x = x;
    projectile.z = z;
    projectile.alt = alt;
    projectile.hull = 100;
    session.sim.objects.spawn(projectile);
    // ROCK collision scans only on integration ages divisible by four;
    // the freshly spawned round reaches its first scan after age four.
    for _ in 0..4 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    assert!(
        session.sim.objects.get(original.0).unwrap().hull <= 0,
        "projectile impact fatalized the hangar through the central damage path",
    );
    for _ in 0..600 {
        session.step_simulation(&cg_core::SimInputs::default());
    }

    let replacement = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(index, object)| *index != original.0.index && object.alive)
        .find(|(index, object)| {
            let id = cg_core::ObjectId {
                index: *index,
                generation: object.generation,
            };
            session.sim.object_type_index(id) == Some(expected_dead_type)
        })
        .map(|(index, object)| cg_core::ObjectId {
            index,
            generation: object.generation,
        })
        .expect("COLL spawned the adjacent dead replacement object");

    session.sync_dynamic_object_render_bindings();
    let binding = session
        .object_models
        .iter()
        .find(|binding| binding.id.index == replacement.index)
        .expect("dynamic replacement object has a render binding");
    assert_eq!(binding.type_index, expected_dead_type);
    assert!(
        !binding.parts.is_empty(),
        "replacement binding uses the dead rubble plot"
    );
    assert!(object_binding_matches_current_type(&session.sim, binding));
}

#[test]
fn airborne_aircraft_death_keeps_a_render_binding_through_the_fall() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M1", 32, 20);
    // Any airborne Aircraft-family object works; C1M1's wingman is a WING
    // spawn and starts airborne with the air_goal type bit.
    let aircraft = session
        .object_models
        .iter()
        .find(|binding| {
            cg_mission::move_family(&binding.move_verb) == cg_mission::MoveFamily::Aircraft
        })
        .map(|binding| (binding.id, binding.type_index, binding.dead_type_index))
        .expect("C1M1 aircraft binding present");
    eprintln!(
        "aircraft slot {} live type {} spawn dead_type_index {:?}",
        aircraft.0.index, aircraft.1, aircraft.2
    );
    {
        let object = session
            .sim
            .objects
            .get_mut(aircraft.0)
            .expect("aircraft object");
        assert!(object.airborne(), "chosen aircraft starts airborne");
        object.hull = 0;
    }
    for _ in 0..3 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    let object = session
        .sim
        .objects
        .get(aircraft.0)
        .expect("aircraft object survives the death morph");
    assert!(object.alive, "the falling wreck stays in the object table");
    assert!(
        object.flags & cg_core::sim::OBJECT_DEAD_FLAG != 0,
        "the death morph latches the oracle dead flag"
    );
    let current_type = session.sim.object_type_index(aircraft.0);
    eprintln!(
        "post-death current type {:?} (oracle fixed NPC airborne morph is 0xe)",
        current_type
    );
    assert_eq!(current_type, Some(0xe));
    // The render path runs this synchronization every frame before plotting.
    session.sync_dynamic_object_render_bindings();
    assert!(
        session
            .object_models
            .iter()
            .any(|binding| binding.id == aircraft.0
                && object_binding_matches_current_type(&session.sim, binding)
                && !binding.parts.is_empty()),
        "the falling wreck keeps a renderable binding keyed to its retemplated type",
    );
}

#[test]
fn c1m1_spawn_includes_startpos_in_dynamic_occupancy() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (terrain, palette, mission) =
        load_mission_and_terrain(&mut assets, "C1M1").expect("C1M1 mission and terrain load");
    let mut sim = cg_core::Sim::new();
    let (_bindings, _dead_templates, startslots) = spawn_mission_objects(
        &mut assets,
        "C1M1",
        mission.as_ref(),
        &mut sim,
        &terrain,
        &palette,
    );
    assert_eq!(
        startslots.slots.len(),
        1,
        "C1M1 has one registered STARTPOS slot"
    );
    assert_eq!(
        sim.objects.iter().count(),
        280,
        "oracle dynamic occupancy includes the instantiated STARTPOS/EDIT object"
    );
}

#[test]
fn c1m2_spawn_binds_real_vehicle_ai_and_player_target_flags() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (terrain, palette, mission) =
        load_mission_and_terrain(&mut assets, "C1M2").expect("C1M2 mission and terrain load");
    let mut sim = cg_core::Sim::new();
    let (_bindings, _dead_templates, startpos) = spawn_mission_objects(
        &mut assets,
        "C1M2",
        mission.as_ref(),
        &mut sim,
        &terrain,
        &palette,
    );
    assert!(!startpos.is_empty(), "C1M2 STARTPOS placement parsed");

    // Both M35R convoy trucks are unit U (zero-based 20). Their move
    // verb is TRCK; regressing this binding matters because treating
    // TRCK as a structure leaves the convoy permanently parked even
    // after ROUT writes its byte.
    let unit_u = Some(cg_mission::UnitRef(20));
    let trucks: Vec<_> = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| object.unit == unit_u)
        .collect();
    assert_eq!(trucks.len(), 2, "C1M2 has two unit-U M35R trucks");
    for (index, truck) in trucks {
        assert_eq!(truck.behavior, cg_core::object::Behavior::Vehicle);
        assert!(
            sim.ground_ai_state(cg_core::ObjectId {
                index,
                generation: truck.generation
            })
            .is_some(),
            "TRCK chassis state registered"
        );
    }

    // The X/Y/Z T80 placements carry POS team bit 0x40 over the T80.AI
    // high-priority/collidable template bits and control byte 0x38.
    let tank = sim
        .objects
        .iter_indexed()
        .find(|(_, object)| {
            object.unit == Some(cg_mission::UnitRef(23))
                && object.behavior == cg_core::object::Behavior::Vehicle
        })
        .map(|(index, object)| (index, object.generation, object.flags))
        .expect("unit-X T80 spawned as a vehicle");
    assert_eq!(tank.2 & 0xe3, 0x63, "POS team bit plus T80 template flags");
    let tank_id = cg_core::ObjectId {
        index: tank.0,
        generation: tank.1,
    };
    assert_eq!(sim.ground_ai_state(tank_id).unwrap().control, 0x38);

    let player_model = load_player_model(&mut assets, mission.as_ref(), &palette, "PLAYER.AI")
        .expect("PLAYER.AI theater model loads");
    assert_eq!(
        player_model.object_flags, 0xb3,
        "active|collidable|air|high-priority|good-team PLAYER.AI instance flags"
    );
}

#[test]
fn c1m3_enemy_helicopter_flags_select_salmon_radar_primary() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (terrain, palette, mission) =
        load_mission_and_terrain(&mut assets, "C1M3").expect("C1M3 mission and terrain load");
    let mut sim = cg_core::Sim::new();
    let (_bindings, _dead_templates, _startpos) = spawn_mission_objects(
        &mut assets,
        "C1M3",
        mission.as_ref(),
        &mut sim,
        &terrain,
        &palette,
    );
    let unit_g_helicopters: Vec<_> = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            object.unit == Some(cg_mission::UnitRef(6))
                && object.behavior == cg_core::object::Behavior::Helicopter
        })
        .collect();
    assert_eq!(
        unit_g_helicopters.len(),
        2,
        "C1M3 unit G is one HAVOC plus one WEREWOLF"
    );
    let radar_pens = hud::RadarPens {
        white: 1,
        salmon: 2,
        green: 3,
        cyan: 4,
        yellow: 5,
        orange: 6,
        black: 7,
    };
    for (index, helicopter) in unit_g_helicopters {
        assert_eq!(
            helicopter.flags & 0x73,
            0x73,
            "active/collidable/air/priority/enemy spawn flags"
        );
        let radar_object = hud::RadarObject {
            slot: index as usize,
            x: helicopter.x as i32,
            z: helicopter.z as i32,
            flags: helicopter.flags,
            type_class: Some(3),
            mission_remaining_count: 0,
            target_link: -1,
            terrain_visible: true,
            is_wingman: false,
        };
        assert_eq!(
            hud::radar_blip_colors(&radar_object, 0, radar_pens).0,
            radar_pens.salmon
        );
    }
}

#[test]
fn c1m2_enemy_scan_triggers_convoy_route_and_trcks_move() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M2", 32, 20);
    let player_id = session.sim.player.expect("player spawned");

    // Put the player 100 ft directly ahead of one unit-V BMP-2. The
    // BMP's POS control byte has scan bit 0x01 clear, so this exercises
    // the front-hemisphere threat scan rather than an omnidirectional
    // shortcut. The scan's ENCO(V,P) latch is what the C1M2 trigger uses
    // to route the U/V convoy to K1.
    let (bmp_id, bmp_x, bmp_z, bmp_alt, bmp_yaw) = session
        .sim
        .objects
        .iter_indexed()
        .find(|(index, object)| {
            object.unit == Some(cg_mission::UnitRef(21))
                && object.behavior == cg_core::object::Behavior::Vehicle
                && session
                    .sim
                    .ground_ai_state(cg_core::ObjectId {
                        index: *index,
                        generation: object.generation,
                    })
                    .map(|state| state.control & 0x08 != 0)
                    .unwrap_or(false)
        })
        .map(|(index, object)| {
            (
                cg_core::ObjectId {
                    index,
                    generation: object.generation,
                },
                object.x,
                object.z,
                object.alt,
                object.yaw,
            )
        })
        .expect("unit-V BMP spawned");
    // Kill the other unit-V escort before the first tick. The mission's
    // killed,V,1 trigger is what applies SETA v,113; this keeps the
    // test on the real trigger path rather than poking the control byte.
    let victim_id = session
        .sim
        .objects
        .iter_indexed()
        .find(|(index, object)| {
            object.unit == Some(cg_mission::UnitRef(21))
                && object.behavior == cg_core::object::Behavior::Vehicle
                && *index != bmp_id.index
        })
        .map(|(index, object)| cg_core::ObjectId {
            index,
            generation: object.generation,
        })
        .expect("second unit-V BMP spawned");
    session.sim.objects.get_mut(victim_id).unwrap().hull = 0;

    let ahead = 100 * 87_381;
    let dx = -cg_core::flight::fmul31(ahead as i32, cg_core::flight::oracle_sin(bmp_yaw));
    let dz = -cg_core::flight::fmul31(ahead as i32, cg_core::flight::oracle_cos(bmp_yaw));
    {
        let player = session.sim.objects.get_mut(player_id).unwrap();
        player.x = (bmp_x as i32).wrapping_add(dx) as i64;
        player.z = (bmp_z as i32).wrapping_add(dz) as i64;
        player.alt = bmp_alt;
        player.vx = 0;
        player.vy = 0;
        player.vz = 0;
    }
    assert_eq!(player_flags_for_test(&session), 0xb3);

    // Tick 0 is the BMP threat-scan quantum. POS bit 0x08 holds fire:
    // it permits the SEES/ENCO awareness write but discards the retained
    // target. The trigger interpreter's next 32-tick quantum observes
    // ENCO(V,P) and writes ROUT K1 to the convoy; the separate
    // killed,V,1 trigger applies SETA v,113 and clears hold-fire.
    session.step_simulation(&cg_core::SimInputs::default());
    assert_eq!(
        session.sim.ground_ai_state(bmp_id).unwrap().target,
        None,
        "initial POS control bit 0x08 holds fire while still allowing the awareness latch"
    );
    for _ in 0..32 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    assert_eq!(
        session.sim.ground_ai_state(bmp_id).unwrap().route,
        100,
        "ENCO(V,P) triggered route,v,K1 (compiled K1 = 100)"
    );
    assert_eq!(
        session.sim.ground_ai_state(bmp_id).unwrap().control,
        113,
        "killed,V,1 applied setai,v,113 through the real trigger runtime"
    );
    for _ in 0..16 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    assert_eq!(
        session.sim.ground_ai_state(bmp_id).unwrap().target,
        Some(player_id),
        "with hold-fire cleared, the next scan retains the player as a fire-control target"
    );
    let truck_ids: Vec<_> = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| object.unit == Some(cg_mission::UnitRef(20)))
        .map(|(index, object)| {
            (
                cg_core::ObjectId {
                    index,
                    generation: object.generation,
                },
                object.x,
                object.z,
            )
        })
        .collect();
    assert_eq!(truck_ids.len(), 2);
    for (truck, _, _) in &truck_ids {
        assert_eq!(
            session.sim.ground_ai_state(*truck).unwrap().route,
            100,
            "route,U,K1 reached the TRCK chassis state"
        );
    }

    for _ in 0..300 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (truck, start_x, start_z) in truck_ids {
        let now = session.sim.objects.get(truck).unwrap();
        assert!(
                now.x != start_x || now.z != start_z,
                "unit-U TRCK convoy truck moved after ROUT: start ({start_x:#x},{start_z:#x}) now ({:#x},{:#x})",
                now.x,
                now.z
            );
    }
}

#[test]
fn c1m3_waypoint_trigger_routes_parked_enemy_helicopters() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M3", 32, 20);
    let player_id = session.sim.player.expect("player spawned");

    let helicopters: Vec<_> = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            matches!(
                object.unit,
                Some(cg_mission::UnitRef(6)) | Some(cg_mission::UnitRef(8))
            ) && object.behavior == cg_core::object::Behavior::Helicopter
        })
        .map(|(index, object)| {
            (
                cg_core::ObjectId {
                    index,
                    generation: object.generation,
                },
                object.unit.unwrap(),
                object.x,
                object.z,
                object.alt,
            )
        })
        .collect();
    assert_eq!(
        helicopters.len(),
        4,
        "C1M3 units G/I each contain two parked enemy helicopters"
    );
    for (id, _, _, _, _) in &helicopters {
        assert_eq!(
            session.sim.aircraft_ai_state(*id).unwrap().route,
            0,
            "POS route byte zero parks the helicopter"
        );
    }

    for _ in 0..32 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (id, _, start_x, start_z, _) in &helicopters {
        let now = session.sim.objects.get(*id).unwrap();
        let dx = now.x - start_x;
        let dz = now.z - start_z;
        let drift = ((dx * dx + dz * dz) as f64).sqrt() / 0x15555 as f64;
        assert!(
            drift < 0.1,
            "out-of-range parked helicopter drifted {drift:.3}ft before activation"
        );
    }

    let (a4_x, a4_z) = session.sim.player_waypoints[3];
    {
        let player = session.sim.objects.get_mut(player_id).unwrap();
        player.x = a4_x;
        player.z = a4_z;
        player.vx = 0;
        player.vz = 0;
        player.vy = 0;
    }
    // Trigger evaluation and the WAYP scan share cadence boundaries, but
    // the scan is part of the later object-behavior phase. A contact first
    // scanned at tick 64 is therefore not visible to the trigger evaluator
    // until the following 32-tick evaluation at tick 96. Starting from the
    // post-setup tick-32 phase, 65 steps include that consuming evaluation.
    for _ in 0..65 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (id, unit, _, _, _) in &helicopters {
        let expected = if unit.0 == 6 { 60 } else { 4 };
        assert_eq!(
            session.sim.aircraft_ai_state(*id).unwrap().route,
            expected,
            "waypoint,P,A4 routes unit {} through the mission trigger",
            unit.0
        );
    }

    for _ in 0..500 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (id, unit, start_x, start_z, start_alt) in helicopters {
        let now = session.sim.objects.get(id).unwrap();
        let dx = now.x - start_x;
        let dz = now.z - start_z;
        let horizontal = ((dx * dx + dz * dz) as f64).sqrt() / 0x15555 as f64;
        println!(
            "c1m3 unit {} helo {} start alt {:.1} now alt {:.1} horizontal {:.1}ft rotor {:#x}",
            unit.0,
            id.index,
            start_alt as f64 / 0x15555 as f64,
            now.alt as f64 / 0x15555 as f64,
            horizontal,
            now.dynamics.rotor_rail
        );
        assert!(
            now.dynamics.rotor_rail != 0,
            "triggered unit-{} helicopter spools",
            unit.0
        );
        assert!(
            horizontal > 5.0 || now.alt > start_alt + 5 * 87_381,
            "triggered unit-{} helicopter leaves its parked pose",
            unit.0
        );
    }
}

/// C1M4's two unit-X HINDs spawn inside the expanded obstruction cubes
/// of the neighboring HANGAR2D objects. The byte-decoded HELO scan hits
/// those lower hangars before threat acquisition, writes collective 0xff,
/// and jumps straight to the physics tail at 004598af. Even an airborne
/// player inside the nominal detection radius therefore cannot be
/// acquired while the HINDs remain in their parked poses.
#[test]
fn c1m4_parked_hinds_are_obstruction_masked_by_hangars() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M4", 32, 20);
    let player_id = session.sim.player.expect("player spawned");

    let hinds: Vec<_> = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            object.unit == Some(cg_mission::UnitRef(24))
                && object.behavior == cg_core::object::Behavior::Helicopter
        })
        .map(|(index, object)| {
            (
                cg_core::ObjectId {
                    index,
                    generation: object.generation,
                },
                object.x,
                object.z,
                object.alt,
            )
        })
        .collect();
    assert_eq!(
        hinds.len(),
        2,
        "C1M4 unit X contains the two parked pop-up HINDs"
    );
    for (id, _, _, _) in &hinds {
        let state = session.sim.aircraft_ai_state(*id).unwrap();
        assert_eq!(state.route, 0, "POS route byte zero parks the HIND");
        assert_eq!(
            state.control, 0xf1,
            "POS ai byte installs the omnidirectional finite-ammo control byte"
        );
    }

    // Dormancy: with the player at the distant mission start the rotor
    // actuator is never armed and the airframes do not drift.
    for _ in 0..64 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (id, start_x, start_z, _) in &hinds {
        let now = session.sim.objects.get(*id).unwrap();
        let dx = now.x - start_x;
        let dz = now.z - start_z;
        let drift = ((dx * dx + dz * dz) as f64).sqrt() / 0x15555 as f64;
        assert_eq!(
            session.sim.aircraft_ai_state(*id).unwrap().target,
            None,
            "far player is outside the scan envelope"
        );
        assert_eq!(
            now.dynamics.rotor_rail, 0,
            "dormant HIND rotor rail never starts"
        );
        assert!(drift < 0.1, "dormant HIND drifted {drift:.3}ft");
    }

    // Approach: 500 ft south of the first HIND at 80 ft above the local
    // terrain is inside the dynamically expanded airborne-player
    // detection radius with clear terrain LOS. The obstruction scan still
    // runs first and prevents that acquisition branch from executing.
    if let Some((_, hind_x, hind_z, _)) = hinds.first() {
        let approach_z = *hind_z + 500 * 87_381;
        let ground = session
            .terrain
            .direct_height_world(*hind_x as i32, approach_z as i32) as i64;
        let player = session.sim.objects.get_mut(player_id).unwrap();
        player.x = *hind_x;
        player.z = approach_z;
        player.alt = ground + 80 * 87_381;
        player.vx = 0;
        player.vz = 0;
        player.vy = 0;
        player.dynamics.rotor_rail = 0x4000_0000;
        player.dynamics.rotor_out = 0x4000_0000;
        player.dynamics.rotor_moving = false;
    }
    for _ in 0..64 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (id, _, _, _) in &hinds {
        let state = session.sim.aircraft_ai_state(*id).unwrap();
        assert_eq!(
            state.target, None,
            "the hangar obstruction hit precedes and masks threat acquisition"
        );
        assert_eq!(
            state.controls.bytes[3], 0xff,
            "at/above the hangar origin the HELO writes the oracle obstruction collective"
        );
        assert_eq!(
            session.sim.objects.get(*id).unwrap().dynamics.rotor_rail,
            0,
            "the masked HIND never reaches the target-scan rotor-start branch"
        );
    }
}

/// The PLYR secondary hook (00437d6a) ORs bit 0x01 into the player's
/// DAT_0046c580 capability byte at construction - the omnidirectional
/// threat-scan flag - so the semantic exporter's `control_state` lane
/// matches the oracle's RECL activation state.
#[test]
fn player_construction_sets_the_plyr_hook_control_bit() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (session, _palette) = build_mission_session_sized(&mut assets, "C1M4", 32, 20);
    let player_id = session.sim.player.expect("player spawned");
    let (_, control) = session
        .sim
        .objects
        .route_control(player_id)
        .expect("player control lane installed");
    assert_eq!(
        control & 0x01,
        0x01,
        "PLYR hook arms the threat-scan bit at construction"
    );
}

/// Byte-level regression for the HELO cruise direction. Oracle bytes
/// 0x4598d2..0x4598e6 ADD the scaled cyclic pitch byte into the pitch
/// attitude, so the negative cruise pitch command pitches the airframe
/// nose-down and the lift vector accelerates the helicopter along its
/// nose axis toward the route waypoint. A sign inversion in the pitch
/// integrator previously drove every routed helicopter backwards away
/// from its chain. Here the C1M4 K/L patrols must close substantially on
/// their first compiled waypoints once the rotor rail completes.
#[test]
fn c1m4_air_patrols_close_on_initial_waypoints() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M4", 32, 20);

    let mut patrols = Vec::new();
    for (unit, letter) in [(10u32, b'k'), (11u32, b'l')] {
        let patrol = session
            .sim
            .objects
            .iter_indexed()
            .find(|(_, object)| {
                object.unit == Some(cg_mission::UnitRef(unit))
                    && object.behavior == cg_core::object::Behavior::Helicopter
            })
            .map(|(index, object)| {
                (
                    cg_core::ObjectId {
                        index,
                        generation: object.generation,
                    },
                    object.x,
                    object.z,
                )
            })
            .unwrap_or_else(|| panic!("unit-{unit} patrol spawned"));
        let first = session
            .sim
            .npc_waypoints
            .iter()
            .find(|(group, _)| *group == letter)
            .and_then(|(_, points)| points.first().copied())
            .unwrap_or_else(|| panic!("compiled group {} waypoint chain present", letter as char));
        patrols.push((unit, patrol.0, patrol.1, patrol.2, first));
    }

    let start_ranges: Vec<_> = patrols
        .iter()
        .map(|(_, _, px, pz, (wx, wz))| {
            let dx = wx - px;
            let dz = wz - pz;
            ((dx * dx + dz * dz) as f64).sqrt()
        })
        .collect();

    for _ in 0..1500 {
        session.step_simulation(&cg_core::SimInputs::default());
    }

    for (patrol_index, (unit, id, _, _, (wx, wz))) in patrols.iter().enumerate() {
        let now = session.sim.objects.get(*id).unwrap();
        let state = session.sim.aircraft_ai_state(*id).unwrap();
        let dx = wx - now.x;
        let dz = wz - now.z;
        let range = ((dx * dx + dz * dz) as f64).sqrt();
        println!(
            "patrol unit {unit} range-to-first {:.0}->{:.0}ft route {} pos ({:#x},{:#x})",
            start_ranges[patrol_index] / 0x15555 as f64,
            range / 0x15555 as f64,
            state.route,
            now.x,
            now.z
        );
        assert!(
                range < start_ranges[patrol_index] * 0.75 || state.route != 100 + (unit - 10) as u8 * 10,
                "unit-{unit} patrol closes on or captures its first compiled waypoint instead of flying backwards"
            );
    }
}

#[test]
fn c1m4_convoy_and_air_patrols_activate_from_initial_routes() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C1M4", 32, 20);

    // WEREWOLF uses the WOLF plot verb. Its high and medium slots must
    // carry all five body/rotor parts; the rigid base-part compatibility
    // expansion would discard the rotor discs that keep the helicopter
    // visible at distance. The far slot remains the single low model.
    let wolf = session
        .object_models
        .iter()
        .find(|binding| binding.plot_verb.eq_ignore_ascii_case("wolf"))
        .expect("C1M4 spawns a WOLF helicopter binding");
    assert_eq!(
        wolf.parts.len(),
        5,
        "WOLF high slot body plus four rotor variants"
    );
    assert_eq!(
        wolf.lod_extra[0].1.len(),
        5,
        "WOLF medium slot body plus four rotor variants"
    );
    assert_eq!(
        wolf.lod_extra[1].1.len(),
        1,
        "WOLF far slot is the 1PRT low model"
    );
    assert_eq!(wolf.lod_cutoffs, [Some(15), Some(35)]);

    let convoy: Vec<_> = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            object.unit == Some(cg_mission::UnitRef(9))
                && object.behavior == cg_core::object::Behavior::Vehicle
        })
        .map(|(index, object)| {
            (
                cg_core::ObjectId {
                    index,
                    generation: object.generation,
                },
                object.x,
                object.z,
            )
        })
        .collect();
    assert_eq!(
        convoy.len(),
        4,
        "C1M4 unit J convoy contains BMP/T80/FUELTRKR/M35R"
    );
    for (id, _, _) in &convoy {
        assert_eq!(
            session.sim.ground_ai_state(*id).unwrap().route,
            90,
            "POS field2 installs initial route J1 (compiled ordinal 90)"
        );
    }

    for unit in [10u32, 11u32] {
        let patrols: Vec<_> = session
            .sim
            .objects
            .iter_indexed()
            .filter(|(_, object)| {
                object.unit == Some(cg_mission::UnitRef(unit))
                    && object.behavior == cg_core::object::Behavior::Helicopter
            })
            .map(|(index, object)| cg_core::ObjectId {
                index,
                generation: object.generation,
            })
            .collect();
        assert_eq!(patrols.len(), 1, "C1M4 unit {unit} air patrol spawned");
        let expected_route = 100 + (unit as u8 - 10) * 10;
        assert_eq!(
            session.sim.aircraft_ai_state(patrols[0]).unwrap().route,
            expected_route,
            "POS field2 installs the patrol route"
        );
    }

    for _ in 0..400 {
        session.step_simulation(&cg_core::SimInputs::default());
    }
    for (id, start_x, start_z) in convoy {
        let now = session.sim.objects.get(id).unwrap();
        let dx = now.x - start_x;
        let dz = now.z - start_z;
        let distance = ((dx * dx + dz * dz) as f64).sqrt();
        println!(
            "convoy {} start ({start_x:#x},{start_z:#x}) now ({:#x},{:#x}) distance {:.2}ft",
            id.index,
            now.x,
            now.z,
            distance / 0x15555 as f64
        );
        assert!(
                distance > 20.0 * 87_381 as f64,
                "unit-J convoy vehicle moved at road speed on its initial route: start ({start_x:#x},{start_z:#x}) now ({:#x},{:#x})",
                now.x,
                now.z
            );
    }
    for unit in [10u32, 11u32] {
        let patrol = session
            .sim
            .objects
            .iter()
            .find(|object| {
                object.unit == Some(cg_mission::UnitRef(unit))
                    && object.behavior == cg_core::object::Behavior::Helicopter
            })
            .unwrap_or_else(|| panic!("unit-{unit} patrol remains present"));
        assert!(
            patrol.alive && patrol.hull > 0,
            "unit-{unit} patrol survives route activation"
        );
        assert!(
            patrol.dynamics.rotor_rail != 0,
            "unit-{unit} patrol rotor spools for its initial route"
        );
        println!(
            "patrol unit {unit} alt {:.1}ft rotor {:#x} pos ({:#x},{:#x})",
            patrol.alt as f64 / 0x15555 as f64,
            patrol.dynamics.rotor_rail,
            patrol.x,
            patrol.z
        );
    }
}

#[cfg(test)]
fn player_flags_for_test(session: &MissionSession) -> u32 {
    session
        .sim
        .player
        .and_then(|id| session.sim.objects.get(id))
        .map(|object| object.flags)
        .unwrap_or(0)
}

#[test]
fn c7m7_artillery_strike_on_base_terminates() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C7M7", 32, 20);

    // The defended base is the densest cluster of live, targetable
    // structures on the map.
    let structures: Vec<(u32, i64, i64, i64)> = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            object.alive
                && object.behavior == cg_core::object::Behavior::Structure
                && object.hull > 0
                && object.has_scan_identity()
        })
        .map(|(index, object)| (index, object.x, object.z, object.alt))
        .collect();
    assert!(!structures.is_empty(), "C7M7 has no live structures");
    let mut best = structures[0];
    let mut best_count = 0usize;
    for &(index, x, z, alt) in &structures {
        let count = structures
            .iter()
            .filter(|&&(_, x2, z2, _)| {
                let dx = x - x2;
                let dz = z - z2;
                dx * dx + dz * dz <= (500 * 87_381) * (500 * 87_381)
            })
            .count();
        if count > best_count {
            best_count = count;
            best = (index, x, z, alt);
        }
    }
    let (target_index, tx, tz, target_alt) = best;
    println!(
        "artillery target: slot {target_index} pos ({tx:#x},{tz:#x}) alt {target_alt:#x}, {best_count} neighbours"
    );

    // Park the player directly above the target so the every-8-tick
    // owner-target refresh keeps line of sight for the whole barrage.
    // Hull is inflated so a settling crash cannot end the observation.
    if let Some(player) = session.sim.player {
        if let Some(object) = session.sim.objects.get_mut_index(player.index) {
            object.x = tx;
            object.z = tz;
            object.alt = target_alt + 40 * 87_381;
            object.hull = i64::MAX / 4;
            object.vx = 0;
            object.vz = 0;
            object.vy = 0;
        }
    }

    session.sim.selected_weapon = cg_core::WeaponSlot::Artillery;
    session.sim.weapons.artillery = 8;
    session.sim.current_target = Some(cg_core::ObjectId {
        index: target_index,
        generation: 0,
    });
    session.sim.owner_target_tracking.x = tx;
    session.sim.owner_target_tracking.z = tz;
    session.sim.owner_target_tracking.y = target_alt;
    session.sim.owner_target_tracking.valid = 1;

    // Eight trigger events over eight ticks dispatch all eight artillery
    // calls; each call spawns one 50-round barrage controller.
    let fire_inputs = cg_core::SimInputs {
        trigger_events: 1,
        ..Default::default()
    };
    for _ in 0..8 {
        session.step_simulation(&fire_inputs);
    }

    let mut window_explosions = vec![0usize; 20];
    let mut live_structures = vec![0usize; 20];
    let mut live_effects = vec![0usize; 20];
    let mut behavior_histogram = vec![std::collections::BTreeMap::new(); 20];
    let mut explosion_cells: std::collections::BTreeMap<u64, usize> = std::collections::BTreeMap::new();
    let mut water_explosions: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    // Per-window death accounting: (retired, newly dead-flagged, hull went
    // nonpositive while still alive) transitions observed on live objects.
    let mut death_transitions = vec![(0usize, 0usize, 0usize); 20];
    let mut prev_signature: std::collections::HashMap<u32, (bool, bool, bool)> =
        std::collections::HashMap::new();
    for (index, object) in session.sim.objects.iter_indexed() {
        prev_signature.insert(
            index,
            (
                object.alive,
                object.flags & 0x8000_0000 != 0,
                object.hull > 0,
            ),
        );
    }
    let mut total_ticks = 0usize;
    for window in 0..20 {
        for _ in 0..1500 {
            session.step_simulation(&cg_core::SimInputs::default());
            total_ticks += 1;
            window_explosions[window] += session
                .sim
                .drain_positional_sound_events()
                .iter()
                .filter(|event| event.spec.sound_number == 6 || event.spec.sound_number == 4)
                .inspect(|event| {
                    let key = (((event.x >> 21) as u64) << 32) | ((event.z >> 21) as u32 as u64);
                    *explosion_cells.entry(key).or_insert(0usize) += 1;
                    if event.spec.sound_number == 4 {
                        *water_explosions.entry(window).or_insert(0usize) += 1;
                    }
                })
                .count();
        }
        live_structures[window] = session
            .sim
            .objects
            .iter()
            .filter(|object| {
                object.alive
                    && object.behavior == cg_core::object::Behavior::Structure
                    && object.hull > 0
            })
            .count();
        live_effects[window] = session
            .sim
            .objects
            .iter()
            .filter(|object| object.alive && object.behavior == cg_core::object::Behavior::Effect)
            .count();
        for object in session.sim.objects.iter() {
            if object.alive {
                *behavior_histogram[window]
                    .entry(format!("{:?}", object.behavior))
                    .or_insert(0usize) += 1;
            }
        }
        let mut next_signature: std::collections::HashMap<u32, (bool, bool, bool)> =
            std::collections::HashMap::new();
        for (index, object) in session.sim.objects.iter_indexed() {
            if !matches!(
                object.behavior,
                cg_core::object::Behavior::Effect
                    | cg_core::object::Behavior::Debris
                    | cg_core::object::Behavior::Bullet
            ) {
                next_signature.insert(
                    index,
                    (
                        object.alive,
                        object.flags & 0x8000_0000 != 0,
                        object.hull > 0,
                    ),
                );
            }
        }
        for (index, signature) in &next_signature {
            if let Some(&(prev_alive, prev_deadflag, prev_pos_hull)) = prev_signature.get(index) {
                if prev_alive && !signature.0 {
                    death_transitions[window].0 += 1;
                }
                if !prev_deadflag && signature.1 {
                    death_transitions[window].1 += 1;
                }
                if prev_pos_hull && !signature.2 && signature.0 {
                    death_transitions[window].2 += 1;
                }
            }
        }
        prev_signature = next_signature;
    }
    println!("ticks stepped: {total_ticks}");
    println!("explosion windows (1500 ticks each): {window_explosions:?}");
    println!("live structures per window: {live_structures:?}");
    println!("live effects per window: {live_effects:?}");
    for (window, histogram) in behavior_histogram.iter().enumerate() {
        println!("window {window} behaviors: {histogram:?}");
    }

    // Diagnose what sustains the loop: histogram live Effect kind lanes,
    // age distribution, and count dead-flagged objects still carrying
    // positive hull.
    let mut effect_kinds = std::collections::BTreeMap::new();
    let mut effect_rotors = std::collections::BTreeMap::new();
    let mut effect_ages: Vec<i64> = Vec::new();
    let mut effect_no_kind_old = 0usize;
    let mut dead_flagged = std::collections::BTreeMap::new();
    let mut dead_positive_hull = 0usize;
    for object in session.sim.objects.iter() {
        if !object.alive {
            continue;
        }
        if object.behavior == cg_core::object::Behavior::Effect {
            *effect_kinds
                .entry((object.flags & 0x0f00) >> 8)
                .or_insert(0usize) += 1;
            effect_ages.push(object.age);
            *effect_rotors.entry(object.rotor).or_insert(0usize) += 1;
            if object.flags & 0x0f00 == 0 && object.age > 600 {
                effect_no_kind_old += 1;
            }
        }
        if object.flags & 0x8000_0000 != 0 {
            *dead_flagged
                .entry(format!("{:?}", object.behavior))
                .or_insert(0usize) += 1;
            if object.hull > 0 {
                dead_positive_hull += 1;
            }
        }
    }
    effect_ages.sort_unstable();
    println!("live effect kind nibbles: {effect_kinds:?}");
    println!("live effect rotors: {effect_rotors:?}");
    println!("explosion sites: {:?}", session.sim.debug_explosion_site_counts);
    println!(
        "live effect ages: min={} med={} max={} no-kind-age>600={}",
        effect_ages.first().copied().unwrap_or(-1),
        effect_ages.get(effect_ages.len() / 2).copied().unwrap_or(-1),
        effect_ages.last().copied().unwrap_or(-1),
        effect_no_kind_old
    );
    println!("dead-flagged objects by behavior: {dead_flagged:?}");
    println!("dead-flagged objects with positive hull: {dead_positive_hull}");
    let mut phase_histogram = std::collections::BTreeMap::new();
    let mut phase_histogram_orphaned = std::collections::BTreeMap::new();
    let mut coll_sinking_rows = Vec::new();
    let mut coll_sinking_orphaned = 0usize;
    for (slot, _gen, phase, death_count, hull, alive, alt, ref_alt, upper_extent) in
        session.sim.destruction_phase_snapshot()
    {
        if alive {
            *phase_histogram.entry(phase.clone()).or_insert(0usize) += 1;
            if phase == "CollSinking" {
                coll_sinking_rows.push((slot, death_count, hull, alt, ref_alt, upper_extent));
            }
        } else {
            let is_coll_sinking = phase == "CollSinking";
            *phase_histogram_orphaned.entry(phase).or_insert(0usize) += 1;
            if is_coll_sinking {
                coll_sinking_orphaned += 1;
            }
        }
    }
    println!("destruction phases (live objects): {phase_histogram:?}");
    println!("destruction phases (orphaned/stale): {phase_histogram_orphaned:?}");
    println!("coll-sinking orphaned count: {coll_sinking_orphaned}");
    coll_sinking_rows.sort_by_key(|row| row.1);
    println!(
        "coll-sinking rows sorted by count (slot,count,hull,alt,ref_alt,upper): {:?}",
        &coll_sinking_rows[..coll_sinking_rows.len().min(40)]
    );
    println!(
        "coll-sinking rows tail (slot,count,hull,alt,ref_alt,upper): {:?}",
        &coll_sinking_rows[coll_sinking_rows.len().saturating_sub(40)..]
    );
    println!("death transitions per window (retired, deadflagged, hull->nonpos): {death_transitions:?}");
    println!("water explosions per window: {water_explosions:?}");
    let mut cells: Vec<(u64, usize)> = explosion_cells.into_iter().collect();
    cells.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    println!("top explosion cells (x,z bucket -> count): {:?}", &cells[..cells.len().min(15)]);
    // The barrage and wreckage settle into a low background rate: roughly a
    // dozen enemy aircraft and vehicles keep fighting, so impact explosions
    // continue at a trickle (the oracle tail runs ~1-2 EXPLODE.WAV per 500
    // ticks). The regression this guards is the perpetual ~600-per-window
    // collapse loop, so bound the tail far below that while allowing the
    // ambient combat floor.
    assert!(
        window_explosions[15..].iter().all(|&count| count <= 48),
        "explosion sounds must decay after the barrage and wreckage settle: {window_explosions:?}"
    );
}

#[test]
fn guard_tower_ai_class_selects_oracle_xxx_caption() {
    let archive = Path::new("../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let ai_bytes = assets
        .extract("GDTOWER.AI")
        .unwrap()
        .expect("GDTOWER.AI in RESOURCE.PFF");
    let object_type = cg_mission::parse_ai(&String::from_utf8_lossy(&ai_bytes), cg_mission::Theater::Green).unwrap();
    assert_eq!(object_type.display_name, "GUARD TWR");
    assert_eq!(object_type.object_class, 0);
    assert_eq!(
        mfd::format_tads_caption(object_type.object_class, 699),
        "XXX - 0699 ft"
    );
}

#[test]
fn c8m6_border_guard_npc_waypoints_and_ground_routes_activate() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
    let (mut session, _palette) = build_mission_session_sized(&mut assets, "C8M6", 32, 20);

    // C8M6 has no player waypoint block; the B..P NPC groups are still
    // positional sections of the waypoint data and must parse. Without
    // them every compiled ground route resolves to no waypoint and all
    // routed movers sit static.
    for letter in [b'b', b'c', b'd', b'e', b'f'] {
        assert!(
            session
                .sim
                .npc_waypoints
                .iter()
                .any(|(group, points)| *group == letter && !points.is_empty()),
            "C8M6 NPC waypoint group {} missing",
            letter as char
        );
    }

    let (tank_id, start_x, start_z) = session
        .sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            object.behavior == cg_core::object::Behavior::Vehicle
                && object
                    .unit
                    .map(|unit| (1..=5).contains(&unit.0))
                    .unwrap_or(false)
        })
        .find_map(|(index, object)| {
            let id = cg_core::ObjectId {
                index,
                generation: object.generation,
            };
            let state = session.sim.ground_ai_state(id)?;
            (state.route != 0).then_some((id, object.x, object.z))
        })
        .expect("C8M6 spawns a routed ground vehicle");

    for _ in 0..1800 {
        session.step_simulation(&cg_core::SimInputs::default());
    }

    let now = session.sim.objects.get(tank_id).expect("tank still live");
    let dx = i128::from(now.x - start_x);
    let dz = i128::from(now.z - start_z);
    let moved_sq = dx * dx + dz * dz;
    let min_move = 50 * 87_381i128;
    assert!(
        moved_sq > min_move * min_move,
        "routed C8M6 vehicle did not translate: delta ({dx},{dz})"
    );
}

/// Diagnostic probe: trace routed ground/air movers in convoy missions so
/// waypoint-route stalls (circling columns) can be distinguished from
/// trigger/route-byte failures. Prints one line per mover per window.
#[test]
#[ignore = "focused mission diagnostic"]
fn convoy_route_probe() {
    for mission_stem in ["C8M6", "C9M2"] {
        let archive =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install/Resource.pff");
        let Ok(file) = std::fs::File::open(&archive) else {
            eprintln!("skipping: {} not present", archive.display());
            return;
        };
        let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
        let (mut session, _palette) =
            build_mission_session_sized(&mut assets, mission_stem, 32, 20);

        let movers: Vec<u32> = session
            .sim
            .objects
            .iter_indexed()
            .filter_map(|(index, object)| {
                let id = cg_core::ObjectId {
                    index,
                    generation: object.generation,
                };
                let (route, _control) = session.sim.objects.route_control(id)?;
                (route != 0).then_some(index)
            })
            .collect();
        eprintln!("{mission_stem} routed movers at spawn: {movers:?}");

        for tick in 0..10800 {
            session.step_simulation(&cg_core::SimInputs::default());
            if tick % 600 != 599 && tick != 10799 {
                continue;
            }
            for &index in &movers {
                let Some(object) = session
                    .sim
                    .objects
                    .iter_indexed()
                    .find(|(i, _)| *i == index)
                    .map(|(_, o)| o)
                else {
                    continue;
                };
                let id = cg_core::ObjectId {
                    index,
                    generation: object.generation,
                };
                let (route, control) = session.sim.objects.route_control(id).unwrap_or((0, 0));
                eprintln!(
                    "{mission_stem} t={} slot={} unit={} route={route:3} ctl={control:02x} x={} z={} yaw={} alive={} hull={}",
                    tick + 1,
                    index,
                    object.unit.map(|u| u.0).unwrap_or(0),
                    object.x >> 19,
                    object.z >> 19,
                    object.yaw,
                    object.alive,
                    object.hull,
                );
            }
        }
    }
}
