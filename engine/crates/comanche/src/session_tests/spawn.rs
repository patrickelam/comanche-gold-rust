use super::*;

/// The baked Apache roster profile: Comanche-only equipment removed,
/// APACHE.AI visual model, sixteen hardpoints.
fn apache_profile() -> cg_core::VehicleProfile {
    cg_aircraft::resolve_profile("apache").expect("apache is a roster airframe")
}

#[test]
fn apache_profile_spawns_assembly_ownship_and_flies() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (mut session, _palette) = crate::mission_setup::build_mission_session_sized_with_loadout(
        &mut vfs,
        "C1M1",
        320,
        200,
        None,
        apache_profile(),
    );
    // The ownship visual loads through the generic assembly path, not the
    // 24-part COMA table.
    let model = session
        .player_model
        .as_ref()
        .expect("apache player model loaded");
    match &model.kind {
        crate::mission_objects::PlayerModelKind::Assembly { parts, plot_verb } => {
            assert_eq!(plot_verb, "helo", "APACHE.AI uses the generic helo verb");
            assert!(!parts.is_empty());
        }
        crate::mission_objects::PlayerModelKind::Coma(_) => {
            panic!("apache must not load through the COMA layout")
        }
    }
    let diagram = session
        .player_damage_diagram
        .as_ref()
        .expect("apache generated damage diagram");
    assert!(
        diagram.zone_points.iter().all(|points| !points.is_empty()),
        "apache diagram carries geometry for all seven damage subsystems"
    );
    // The sim-side spawn registered the player type from APACHE.AI's own
    // collision model rather than falling back to the 0xb3 flag mask.
    let player_id = session.sim.player.expect("player spawned");
    let player = session.sim.objects.get(player_id).expect("player live");
    assert_eq!(player.flags & 0x80, 0x80, "good-team bit present: real type registration");
    assert!(player.alive);
    // The airframe flies: thirty ticks of spool-up and idle physics run
    // without departure, and the external ownship assembly articulates.
    for _ in 0..30 {
        session.advance(&empty_input());
    }
    let player = session.sim.objects.get(player_id).expect("player still live");
    assert!(player.alive);
    assert_ne!(
        player.dynamics.rotor_rail, 0,
        "rotor spool rail driven off zero by the auto-start"
    );
    // Fixed-gear airframe: the gear channel never leaves its initial
    // deployed state - the actuator toggle is inert without retractable
    // gear, so the lane sits exactly where spawn put it.
    assert_eq!(
        player.dynamics.gear_channel,
        5 << 28,
        "fixed gear lane never drives off the deployed endpoint"
    );
}

#[test]
fn attack_roster_profiles_spawn_assembly_ownships_and_fly() {
    // Every baked-roster airframe end to end: the .AI record parses,
    // the parts load through the generic assembly path, the player
    // registers good-team, and thirty ticks of spool-up physics run
    // without departure. The Werewolf row pins the coaxial `wolf` plot
    // verb; everything else flies the generic `helo` layout.
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let roster: &[(&str, &str)] = &[
        ("havoc", "helo"),
        ("hind", "helo"),
        ("tiger", "helo"),
        ("rooivalk", "helo"),
        ("scobra", "helo"),
        ("werewolf", "wolf"),
        ("gazelle", "helo"),
        ("blackhawk", "helo"),
        ("mi8", "helo"),
    ];
    for &(section, expected_verb) in roster {
        let profile = cg_aircraft::resolve_profile(section)
            .unwrap_or_else(|| panic!("{section} is a roster airframe"));
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized_with_loadout(
                &mut vfs,
                "C1M1",
                320,
                200,
                None,
                profile,
            );
        let model = session
            .player_model
            .as_ref()
            .unwrap_or_else(|| panic!("{section} player model loaded"));
        match &model.kind {
            crate::mission_objects::PlayerModelKind::Assembly { parts, plot_verb } => {
                assert_eq!(
                    plot_verb, expected_verb,
                    "{section} assembly plot verb"
                );
                assert!(!parts.is_empty(), "{section} assembly carries parts");
            }
            crate::mission_objects::PlayerModelKind::Coma(_) => {
                panic!("{section} must not load through the COMA layout")
            }
        }
        assert!(
            session.player_damage_diagram.is_some(),
            "{section} generated a non-Comanche damage diagram"
        );
        let player_id = session
            .sim
            .player
            .unwrap_or_else(|| panic!("{section} player spawned"));
        let player = session
            .sim
            .objects
            .get(player_id)
            .unwrap_or_else(|| panic!("{section} player live"));
        assert_eq!(
            player.flags & 0x80,
            0x80,
            "{section} spawns good-team despite enemy-authored .AI record"
        );
        for _ in 0..30 {
            session.advance(&empty_input());
        }
        let player = session
            .sim
            .objects
            .get(player_id)
            .unwrap_or_else(|| panic!("{section} player still live"));
        assert!(player.alive, "{section} survived thirty ticks");
        assert_ne!(
            player.dynamics.rotor_rail, 0,
            "{section} rotor spool rail driven off zero"
        );
        assert_eq!(
            player.dynamics.gear_channel,
            5 << 28,
            "{section} fixed gear never leaves the deployed endpoint"
        );
    }
}

#[test]
fn comanche_variant_profiles_keep_the_coma_layout() {
    // The Buff/Xtreme health variants are authored as full Comanche
    // airframes: their .AI records carry the same 24-part articulated
    // layout, so they render through the byte-exact COMA plot table and
    // differ from stock only in hull.
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    for section in ["buff", "xtrm"] {
        let profile = cg_aircraft::resolve_profile(section)
            .unwrap_or_else(|| panic!("{section} is a roster airframe"));
        let (session, _palette) = crate::mission_setup::build_mission_session_sized_with_loadout(
            &mut vfs,
            "C1M1",
            320,
            200,
            None,
            profile,
        );
        let model = session
            .player_model
            .as_ref()
            .unwrap_or_else(|| panic!("{section} player model loaded"));
        assert!(
            matches!(
                model.kind,
                crate::mission_objects::PlayerModelKind::Coma(_)
            ),
            "{section} keeps the COMA layout"
        );
        assert!(
            session.player_damage_diagram.is_none(),
            "{section} keeps the oracle Comanche damage vector art"
        );
    }
}

#[test]
fn comanche_spawn_unchanged_next_to_apache() {
    let Some(mut vfs) = regression_asset_vfs() else {
        return;
    };
    let (session, _palette) = crate::mission_setup::build_mission_session_sized_with_loadout(
        &mut vfs,
        "C1M1",
        320,
        200,
        None,
        cg_core::VehicleProfile::COMANCHE,
    );
    let model = session
        .player_model
        .as_ref()
        .expect("comanche player model loaded");
    assert!(
        matches!(
            model.kind,
            crate::mission_objects::PlayerModelKind::Coma(_)
        ),
        "the oracle airframe keeps the COMA layout"
    );
    assert!(
        session.player_damage_diagram.is_none(),
        "the oracle airframe keeps the byte-decoded damage vector art"
    );
}

#[derive(Default)]
struct SyntheticAssets {
    files: std::collections::HashMap<String, Vec<u8>>,
}

impl SyntheticAssets {
    fn insert(&mut self, name: &str, bytes: Vec<u8>) {
        self.files.insert(name.to_ascii_uppercase(), bytes);
    }
}

impl AssetSource for SyntheticAssets {
    fn extract(&mut self, name: &str) -> Result<Option<Vec<u8>>, cg_asset::PffError> {
        Ok(self.files.get(&name.to_ascii_uppercase()).cloned())
    }

    fn exists(&mut self, name: &str) -> bool {
        self.files.contains_key(&name.to_ascii_uppercase())
    }
}

fn synthetic_mission(ai_files: &[&str]) -> cg_mission::Mission {
    cg_mission::Mission {
        header: cg_mission::MissionHeader {
            terrain_camo: "green".to_string(),
            color_map: String::new(),
            elevation_map: String::new(),
            character_map: String::new(),
            char_displacement: String::new(),
            char_shader: String::new(),
            char_color: String::new(),
            cloud_layer: String::new(),
            sky_gradient: String::new(),
            sun_object: String::new(),
            star_field: String::new(),
            sun_slope: 25,
            lowest_elevation: 0,
            cloud_layer_feet: 0,
            terrain_scale_bits: 20,
            gamma: 128,
            saturation: 128,
            rgb: [128, 128, 128],
            cannon_rounds: 0,
            rockets: 0,
            stingers: 0,
            hellfire: 0,
            artillery: 0,
            wingmen: 0,
            sidewinders: 0,
            line_of_sight: false,
            line_of_sight_byte: 0,
            show_efams: false,
            music: "A".to_string(),
            mission_type: 1,
            copilot: true,
            copilot_byte: 0,
            ideal_altitude: 40,
            magic_pal: 0,
            obj_weight: 0,
            snowfall: 0,
            fixed_loadout_suppression: 0,
        },
        ai_files: ai_files.iter().map(|name| (*name).to_string()).collect(),
        waypoints: Vec::new(),
        wind_segments: Vec::new(),
        npc_waypoints: Vec::new(),
        trigger_sections: Vec::new(),
    }
}

fn synthetic_ai(move_verb: &str, collidable: bool) -> Vec<u8> {
    let collidable = if collidable { "1" } else { "0" };
    format!(
            ">g\npart.3do\n<\n>d\npart.3do\n<\n>s\npart.3do\n<\n<<\nNULL,0,100\nNULL,0\nNULL,0\n{move_verb}\n<\n{collidable}\n0\n0\n0\n0\n0\n0\n10\n0\nSynthetic\n<\n"
        )
        .into_bytes()
}

fn synthetic_pos_record(type_index: u8, packed_unit: u8, field2: u8, field3: u8) -> Vec<u8> {
    let mut record_bytes = vec![type_index, packed_unit, field2, field3];
    for value in [
        0x0008_0000u32,
        0x0010_0000u32,
        0xffff_ffffu32,
        0,
        0x1111_1111,
        0x2222_2222,
    ] {
        record_bytes.extend_from_slice(&value.to_le_bytes());
    }
    record_bytes
}

fn synthetic_spawn_fixture(
    assets: &mut SyntheticAssets,
    mission: &cg_mission::Mission,
    sim: &mut cg_core::Sim,
) -> (Vec<ObjectRenderBinding>, MissionStartSlots, Terrain) {
    let terrain = Terrain::new(4, &vec![0u8; 16], &vec![0u8; 16]);
    let palette = [[0u8; 3]; 256];
    let (bindings, _dead_templates, slots) =
        spawn_mission_objects(assets, "SYN", Some(mission), sim, &terrain, &palette);
    (bindings, slots, terrain)
}

#[test]
fn synthetic_startpos_spawns_dynamic_edit_object_and_registers_ten_slots() {
    let mut assets = SyntheticAssets::default();
    assets.insert("STARTPOS.AI", synthetic_ai("EDIT", false));
    let mut position_records = Vec::new();
    for packed_unit in 0..11u8 {
        position_records.extend_from_slice(&synthetic_pos_record(0, packed_unit, 0x21, 0x99));
    }
    assets.insert("SYN.POS", position_records);
    let mission = synthetic_mission(&["STARTPOS"]);
    let mut sim = cg_core::Sim::new();
    let initial_rng = sim.wind.rng;

    let (bindings, slots, terrain) = synthetic_spawn_fixture(&mut assets, &mission, &mut sim);

    assert!(
        bindings.is_empty(),
        "EDIT plot output is editor-only, not mission-rendered"
    );
    assert_eq!(
        sim.objects.iter().count(),
        MissionStartSlots::CAPACITY,
        "the EDIT constructor returns before object allocation once the start table is full"
    );
    assert_eq!(
        slots.slots.len(),
        MissionStartSlots::CAPACITY,
        "start-slot registration saturates at ten"
    );
    assert!(slots.slots.iter().all(|slot| slot.object.index >= 10));
    let first = slots.slots[0];
    let object = sim
        .objects
        .get(first.object)
        .expect("registered STARTPOS object live");
    assert_eq!(
        (object.x, object.z, object.alt, object.yaw),
        (first.x, first.z, first.alt, first.yaw)
    );
    assert_eq!(
        object.pitch, 0,
        "flat terrain ground alignment replaces POS pitch"
    );
    assert_eq!(
        object.roll, 0,
        "flat terrain ground alignment replaces POS roll"
    );
    assert_eq!(
        object.alt,
        terrain.direct_height_world(object.x as i32, object.z as i32) as i64
    );
    assert_eq!(
        sim.objects.route_control(first.object),
        Some((0x21, 0x99)),
        "EDIT placements also receive the universal POS route/control byte lanes"
    );

    let mut expected_rng = initial_rng;
    for _ in 0..20 {
        cg_mission::advance_oracle_rng(&mut expected_rng);
    }
    assert_eq!(
        sim.wind.rng, expected_rng,
        "two common-init master-RNG draws per successful object"
    );
}

#[test]
fn synthetic_pos_separator_gate_terminates_spawn_stream() {
    let mut assets = SyntheticAssets::default();
    assets.insert("COLL.AI", synthetic_ai("COLL", true));
    let mut position_records = synthetic_pos_record(0, 1, 0, 0);
    position_records.extend_from_slice(&[0xff; 4]);
    position_records.extend_from_slice(&synthetic_pos_record(0, 2, 0, 0));
    position_records.extend_from_slice(&[0xff; 4]);
    position_records.extend_from_slice(&synthetic_pos_record(0, 3, 0, 0));
    assets.insert("SYN.POS", position_records);
    let mission = synthetic_mission(&["COLL"]);

    let mut solo_sim = cg_core::Sim::new();
    let mut solo_assets = SyntheticAssets::default();
    solo_assets.insert("COLL.AI", synthetic_ai("COLL", true));
    solo_assets.insert("SYN.POS", assets.files["SYN.POS"].clone());
    let (_bindings, _slots, _terrain) =
        synthetic_spawn_fixture(&mut solo_assets, &mission, &mut solo_sim);
    // Oracle tick-0 evidence (C2M1): a single-player load stops at the
    // first POS separator - later player-count tiers never spawn.
    assert_eq!(
        solo_sim.objects.iter().count(),
        1,
        "single-player threshold terminates the POS stream at the first separator"
    );

    let mut multiplayer_sim = cg_core::Sim::new();
    multiplayer_sim.active_player_count = 2;
    let (_bindings, _slots, _terrain) =
        synthetic_spawn_fixture(&mut assets, &mission, &mut multiplayer_sim);
    let units: Vec<_> = multiplayer_sim
        .objects
        .iter()
        .filter_map(|object| object.unit)
        .collect();
    assert_eq!(
        units,
        vec![cg_mission::UnitRef(1), cg_mission::UnitRef(2)],
        "threshold two terminates the entire POS load at the second separator"
    );
}

#[test]
fn synthetic_pos_team_bits_apply_only_to_collidable_templates() {
    let mut assets = SyntheticAssets::default();
    assets.insert("COLL.AI", synthetic_ai("COLL", true));
    assets.insert("FREE.AI", synthetic_ai("NULL", false));
    let mut pos = synthetic_pos_record(0, 0xc1, 0, 0);
    pos.extend_from_slice(&synthetic_pos_record(1, 0xc2, 0, 0));
    assets.insert("SYN.POS", pos);
    let mission = synthetic_mission(&["COLL", "FREE"]);
    let mut sim = cg_core::Sim::new();

    let (_bindings, _slots, _terrain) = synthetic_spawn_fixture(&mut assets, &mission, &mut sim);
    let objects: Vec<_> = sim.objects.iter().collect();
    assert_eq!(objects.len(), 2);
    assert_eq!(
        objects[0].flags & 0xc0,
        0xc0,
        "collidable template receives POS high bits"
    );
    assert_eq!(
        objects[1].flags & 0xc0,
        0,
        "noncollidable template rejects POS high bits"
    );
}

#[test]
fn synthetic_wing_secondary_shape_and_multiplayer_suppression() {
    let build = |active_players: u32| {
        let mut assets = SyntheticAssets::default();
        assets.insert("WING.AI", synthetic_ai("WING", true));
        assets.insert("SYN.POS", synthetic_pos_record(0, 1, 7, 0x58));
        let mission = synthetic_mission(&["WING"]);
        let mut sim = cg_core::Sim::new();
        sim.active_player_count = active_players;
        let (_bindings, _slots, terrain) = synthetic_spawn_fixture(&mut assets, &mission, &mut sim);
        (sim, terrain)
    };

    let (sim, terrain) = build(1);
    let object = sim
        .objects
        .iter()
        .next()
        .expect("single-player WING spawned");
    let id = cg_core::ObjectId {
        index: 10,
        generation: object.generation,
    };
    let ai = sim
        .aircraft_ai_state(id)
        .expect("WING aircraft state registered");
    assert_eq!(ai.route, 7);
    assert_eq!(
        ai.control, 0x58,
        "post-hook loader overwrite preserves POS byte 3 verbatim"
    );
    assert_eq!(ai.ammo, cg_mission::WING_SECONDARY_AMMO);
    assert_eq!(
        sim.objects.route_control(id),
        Some((7, 0x58)),
        "the universal POS lane retains record bytes 2/3 verbatim"
    );
    assert_eq!(object.dynamics.gear_channel, 0x5000_0000);
    assert_eq!(
        object.dynamics.gear_offset,
        cg_mission::WING_SECONDARY_VERTICAL_EXTENT
    );
    assert_eq!(
        object.pitch,
        cg_mission::wing_secondary_pitch(0),
        "flat terrain receives only nose-down trim"
    );
    assert_eq!(
        object.alt,
        terrain.direct_height_world(object.x as i32, object.z as i32) as i64
            - cg_mission::WING_SECONDARY_VERTICAL_EXTENT as i64
    );

    let (multiplayer_sim, _) = build(2);
    assert_eq!(
        multiplayer_sim.objects.iter().count(),
        0,
        "WING POS object suppressed for two players"
    );
}

#[test]
fn synthetic_nanu_shal_lcac_are_vehicle_class_without_trck_trac_state() {
    let mut assets = SyntheticAssets::default();
    for name in ["NANU", "SHAL", "LCAC"] {
        assets.insert(&format!("{name}.AI"), synthetic_ai(name, true));
    }
    let mut position_records = Vec::new();
    for type_index in 0..3u8 {
        position_records.extend_from_slice(&synthetic_pos_record(
            type_index,
            1,
            0x20 + type_index,
            0x40 + type_index,
        ));
    }
    assets.insert("SYN.POS", position_records);
    let mission = synthetic_mission(&["NANU", "SHAL", "LCAC"]);
    let mut sim = cg_core::Sim::new();

    let (_bindings, _slots, _terrain) = synthetic_spawn_fixture(&mut assets, &mission, &mut sim);
    let objects: Vec<_> = sim.objects.iter_indexed().collect();
    assert_eq!(objects.len(), 3);
    for (object_index, object) in objects {
        assert_eq!(object.behavior, cg_core::object::Behavior::Vehicle);
        let id = cg_core::ObjectId {
            index: object_index,
            generation: object.generation,
        };
        let record_ordinal = (object_index - 10) as u8;
        assert_eq!(
            sim.objects.route_control(id),
            Some((0x20 + record_ordinal, 0x40 + record_ordinal)),
            "universal POS lanes are written even without a recognized ground-chassis verb"
        );
        assert!(
                sim.ground_ai_state(id).is_none(),
                "naval verbs share the ground constructor but are not forced into TRCK/TRAC chassis state"
            );
    }
}
