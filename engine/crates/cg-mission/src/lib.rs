//! Mission subsystem: .MIS parsing, trigger compilation to typed IR,
//! oracle once-only-edge rule runtime.
//!
//! Oracle anchors: MISMGR/TRIGMGR, trigger_compile 00462f53, interpreter
//! 00463b7c. Implementation spec: `docs/specs/mission-format.md`,
//! `docs/fn-db/trigger-system.md`. Structurally independent typed IR per
//! the architecture's behavioral-equivalence decision - operand scaling,
//! connective inversion and edge-trigger semantics match exactly.

pub mod ai;
pub mod fixed_math;
pub mod fixed_trig;
pub mod inf;
pub mod jim;
pub mod mis;
pub mod music;
pub mod ord;
pub mod pos;
pub mod preflight;
pub mod rng_ledger;
pub mod runtime;
pub mod text;
pub mod trigger;

pub use ai::{
    adjacent_dead_type_index, advance_oracle_rng, advance_oracle_rng_at, assembly_joint, assembly_role_visible,
    dead_type_class, is_dead_type_name, move_family, object_type_flags, parse_ai,
    plot_assembly, plot_parts, plot_verb_has_assembly, pump_linkage_angles,
    sock_joint1_step, sock_joint1_target, sock_joint23, sock_yaw_step,
    wing_pos_suppressed, wing_secondary_control, wing_secondary_pitch,
    ArticulationState, AssemblyPart, AssemblyRole, DeadTypeClass, MoveFamily, ObjectType,
    PlotPart, PlotSlot, Theater, WindSegment, WindState,
    WIND_GUST_SHAPE, WING_SECONDARY_AMMO, WING_SECONDARY_PITCH_TRIM, WING_SECONDARY_VERTICAL_EXTENT,
};
pub use fixed_math::{
    attachment_displacement, forward_rotate_vector, inverse_rotate_vector, oracle_angle_degree_fraction,
    oracle_angle_degree_fraction_signed, oracle_angle_degrees, oracle_angle_degrees_signed,
    oracle_angle_turn_fraction, position_units_for_feet, rotate_roll_pitch_yaw, rotate_transform_stack,
    scale_attachment_component,
    signed_dword, signed_dword_add, signed_high_product, sin512_entry, sine_table_product, trig_pair,
    unsigned_high_product, RotationTrig, TransformEntry, ANGLE_UNITS_PER_DEGREE, IDENTITY_COSINE,
    POSITION_UNITS_PER_FOOT, rotation_product,
};
pub use inf::{parse_inf, InfResources};
pub use jim::{parse_jim, JimFile, JimRecord};
pub use mis::{parse, Mission, MissionHeader, Waypoint};
pub use ord::{parse_ord, parse_ord_bytes, OrdFile};
pub use pos::{
    gated_items, gated_len, parse as parse_pos, parse_gated, parse_report as parse_pos_report,
    savegame_placement, savegame_type_index_qualifies, separator_threshold, serialize as serialize_pos,
    serialize_placements as serialize_pos_placements, serialize_savegame_objects, PosError, PosItem,
    PosLocatedItem, PosObjectState, PosParseReport, PosPlacement, POS_RECORD_LEN, POS_SEPARATOR_DWORD,
    POS_SEPARATOR_LEN,
};
pub use preflight::{
    LoadoutState, LoadoutStores, OrdnanceFamily, PreflightMission, HARDPOINT_LAYOUT,
    INTERNAL_HARDPOINTS, TOTAL_HARDPOINTS,
};
pub use music::{
    parse_mpl, playlist_name, select_state, AdaptiveMusic, MusicInput, MusicScanTimers, MusicState,
    Playlist, Row as MusicRow, Sequencer as MusicSequencer, ALERT_TIMER_RELOAD,
    COMBAT_TIMER_RELOAD, SPECIAL_AIRCRAFT_SLOTS,
};
pub use runtime::{
    oracle_ground_distance, script_waypoint_position, trigger_evaluation_due, wrapped_position_delta,
    DestructionCountdown, Effect, ObjectPositionSample, OraclePositionTable, TriggerRuntime,
    WaypointLatchBitmap, WorldState, OBJECT_POSITION_BASE, OBJECT_TABLE_SLOTS,
    POSITION_TABLE_ENTRIES, WAYPOINT_CAPTURE_RANGE,
};
pub use text::decode_oracle_text_bytes;
pub use trigger::{
    compile_embedded_wingman_alert_script, compile_mission_trigger_stream, compile_section,
    decode_group_unit, decode_position_unit, decode_unit, embedded_wingman_alert_lines,
    Connective, Rule, SoundName, UnitRef, Verb, EMBEDDED_WINGMAN_ALERT_RULES,
    EMBEDDED_WINGMAN_ALERT_SCRIPT,
};

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::trigger::compile_section;
    use std::path::Path;

    #[test]
    fn mp01_parses_and_compiles() {
        let pff_path = Path::new("../../game/install/Cgold.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let raw = archive.extract("MP01.MIS").unwrap().expect("MP01.MIS in archive");
        let text = String::from_utf8_lossy(&raw);
        let mission = parse(&text).expect("MP01.MIS parses");
        assert_eq!(mission.header.color_map.to_lowercase(), "mp01_c.pcx");
        assert_eq!(mission.header.elevation_map.to_lowercase(), "mp01_d.pcx");
        // the real mission trigger section must compile - MP01 has the two
        // documented time/end and time/text rules
        assert!(!mission.trigger_sections.is_empty(), "trigger sections found");
        let mut total_rules = 0;
        for section in &mission.trigger_sections {
            total_rules += compile_section(section).expect("trigger section compiles").len();
        }
        assert!(total_rules >= 2, "MP01's documented rules compiled");
        assert!(!mission.trigger_sections.is_empty(), "trigger sections found");
        // every detected mission trigger section compiles
        for section in &mission.trigger_sections {
            let rules = compile_section(section).expect("trigger section compiles");
            assert!(!rules.is_empty());
        }
    }

    #[test]
    fn mp01_oracle_stream_appends_embedded_rules_after_first_mission_stream() {
        let pff_path = Path::new("../../game/install/Cgold.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let raw = archive.extract("MP01.MIS").unwrap().expect("MP01.MIS in archive");
        let mission = parse(&String::from_utf8_lossy(&raw)).expect("MP01.MIS parses");
        let mission_count = compile_section(&mission.trigger_sections[0]).unwrap().len();
        let rules = compile_mission_trigger_stream(&mission).unwrap();
        assert_eq!(rules.len(), mission_count + EMBEDDED_WINGMAN_ALERT_RULES);
        assert_eq!(rules[mission_count].conditions[0].1, Verb::WingmanEvent { id: 1 });
        assert_eq!(rules[mission_count + 8].actions[0], Verb::Play { asset: SoundName::parse("OCV017.WAV").unwrap() });
        assert_eq!(rules[mission_count + 11].conditions[0].1, Verb::TargetAir);
    }

    #[test]
    fn arithmetic_position_operand_missions_compile_complete_rule_streams() {
        let pff_path = Path::new("../../game/install/Resource.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        for (mission_name, expected_mission_rules) in [
            ("C3M1.MIS", 64usize),
            ("C3M4.MIS", 50usize),
            ("C3M7.MIS", 58usize),
            ("C5M6.MIS", 63usize),
            ("C0M7.MIS", 50usize),
        ] {
            let raw = archive.extract(mission_name).unwrap().expect("mission in RESOURCE.PFF");
            let mission = parse(&String::from_utf8_lossy(&raw)).expect("mission parses");
            let section = mission.trigger_sections.first().expect("mission trigger section");
            let mission_rules = compile_section(section).expect("mission trigger section compiles");
            assert_eq!(
                mission_rules.len(),
                expected_mission_rules,
                "{mission_name} mission-authored rule count"
            );
            let complete = compile_mission_trigger_stream(&mission).expect("complete oracle stream compiles");
            assert_eq!(
                complete.len(),
                expected_mission_rules + EMBEDDED_WINGMAN_ALERT_RULES,
                "{mission_name} mission stream plus embedded wingman/alert pass"
            );
        }
    }

    #[test]
    fn c1m1_fort_rucker_triggers_compile() {
        let pff_path = Path::new("../../game/install/Resource.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let raw = archive.extract("C1M1.MIS").unwrap().expect("C1M1.MIS in archive");
        let text = String::from_utf8_lossy(&raw);
        let mission = parse(&text).expect("C1M1.MIS parses");
        assert_eq!(mission.header.color_map.to_lowercase(), "c1m1_c.pcx");
        assert_eq!(mission.ai_files.len(), 60);
        assert_eq!(mission.wind_segments.len(), 6);
        assert_eq!(mission.wind_segments[0].heading, 203u32 << 0x18);
        assert_eq!(mission.wind_segments[0].speed, 7);
        assert_eq!(mission.waypoints.len(), 10, "wind rows must not shift the A-waypoint namespace");
        assert!(mission.waypoints.iter().all(|waypoint| !waypoint.name.eq_ignore_ascii_case("w")));
        let j_group = mission
            .npc_waypoints
            .iter()
            .find(|(letter, _)| *letter == b'j')
            .expect("NPC waypoint group J");
        assert_eq!(j_group.1.len(), 10);
        assert_eq!(j_group.1[0], (5824, 3490));
        let mut total_rules = 0;
        for section in &mission.trigger_sections {
            total_rules += compile_section(section).expect("C1M1 trigger section compiles").len();
        }
        assert!(total_rules >= 70, "C1M1 instructor/training rules compiled: {total_rules}");
    }

    #[test]
    fn retail_ord_and_jim_samples_parse_when_resource_archive_is_present() {
        let pff_path = Path::new("../../game/install/Resource.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let names: Vec<String> = archive
            .entries()
            .iter()
            .map(|entry| entry.name.clone())
            .filter(|name| {
                name.to_ascii_lowercase().ends_with(".ord")
                    || name.to_ascii_lowercase().ends_with(".jim")
            })
            .collect();
        assert!(names.len() > 100, "retail archive exposes the ORD/JIM mission set");
        for name in names {
            let raw = archive.extract(&name).unwrap().expect("entry extracts");
            if name.to_ascii_lowercase().ends_with(".ord") {
                parse_ord(&String::from_utf8_lossy(&raw))
                    .unwrap_or_else(|error| panic!("{name}: {error}"));
            } else {
                parse_jim(&raw).unwrap_or_else(|error| panic!("{name}: {error}"));
            }
        }
    }

    #[test]
    fn c1m1_ord_jim_caption_precedence_matches_retail_sample_shape() {
        let pff_path = Path::new("../../game/install/Resource.pff");
        if !pff_path.exists() {
            return;
        }
        let file = std::fs::File::open(pff_path).unwrap();
        let mut archive = cg_asset::pff::Pff::open(file).unwrap();
        let ord_raw = archive.extract("C1M1.ORD").unwrap().expect("C1M1.ORD in archive");
        let jim_raw = archive.extract("C1M1.JIM").unwrap().expect("C1M1.JIM in archive");
        let ord = parse_ord(&String::from_utf8_lossy(&ord_raw)).expect("C1M1.ORD parses");
        let jim = parse_jim(&jim_raw).expect("C1M1.JIM parses");
        assert!(ord.briefing.contains("|<"));
        assert_eq!(ord.objectives.len(), 5);
        assert_eq!(ord.map_image.to_ascii_lowercase(), "c1m1_c.pcx");
        assert_eq!(ord.waypoint_captions.len(), 11);
        assert_eq!(jim.waypoint_records.len(), 11);
        assert_eq!(jim.objective_records.len(), 4);
        assert_eq!(jim.fallback_captions.len(), 11);
        assert_eq!(jim.waypoint_caption(&ord, 0), Some("FOB Viper"));
        assert_eq!(jim.objective_caption(&ord, 0), Some("Bridge"));
        assert_eq!(jim.objective_caption(&ord, 3), Some("Ammo Dump"));
    }
}
