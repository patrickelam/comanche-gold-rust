//! Retail mission round-trip gate: every `.MIS` in `game/install/
//! Resource.pff` (plus `Cgold.pff` multiplayer missions when present)
//! parses into a `MissionDocument`, serializes, re-parses into an
//! identical document, and serializes byte-identically a second time.
//! `.POS` additionally asserts byte-exact reconstruction of the original
//! stream. Skipped gracefully when the operator archives are absent.

#[cfg(feature = "asset-tests")]
use cg_asset::AssetSource;
use cg_mission_edit::{
    apply_op, apply_op_with_team, export_pff, export_zip, EditOp, JimRecordDoc, MissionDocument,
    WaypointDoc,
};
#[cfg(feature = "asset-tests")]
use cg_mission_edit::{
    render_terrain_map_png, validate_mission, AssetCatalog, MapOptions, NamedAssets,
};
#[cfg(feature = "asset-tests")]
use std::path::{Path, PathBuf};

#[cfg(feature = "asset-tests")]
fn game_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../game/install")
}

#[cfg(feature = "asset-tests")]
fn open_pff(name: &str) -> Option<cg_asset::Pff<std::fs::File>> {
    let path = game_dir().join(name);
    if !path.exists() {
        eprintln!("skipping: {} not present", path.display());
        return None;
    }
    let file = std::fs::File::open(&path).unwrap();
    Some(cg_asset::Pff::open(file).unwrap())
}

#[cfg(feature = "asset-tests")]
fn mission_stems(pff: &cg_asset::Pff<std::fs::File>) -> Vec<String> {
    let mut stems: Vec<String> = pff
        .entries()
        .iter()
        .map(|entry| entry.name.clone())
        .filter(|entry_name| entry_name.to_ascii_lowercase().ends_with(".mis"))
        .map(|entry_name| entry_name[..entry_name.len() - 4].to_string())
        .collect();
    stems.sort();
    stems
}

/// Retail missions whose `.MIS` uses the older 30-line header (the later
/// fields — snowfall, loadout lock, ideal altitude, magic_pal, obj_weight
/// — are absent). `cg_mission::parse` requires 34 header lines, so these
/// fail at engine-parse level; tolerance for short headers is an engine
/// concern and they are excluded from round-trip/validate gates.
#[cfg(feature = "asset-tests")]
const SHORT_HEADER_MISSIONS: &[&str] = &["C2M9", "MP05"];

#[cfg(feature = "asset-tests")]
fn load_doc(
    assets: &mut cg_asset::Pff<std::fs::File>,
    stem: &str,
) -> Option<(MissionDocument, cg_mission::Mission, Vec<u8>)> {
    let mission_bytes = assets.extract(&format!("{stem}.MIS")).ok()??;
    let mission = match cg_mission::parse(&cg_mission::decode_oracle_text_bytes(&mission_bytes)) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{stem} parse error: {e:?}");
            return None;
        }
    };
    let pos_bytes = assets.extract(&format!("{stem}.POS")).ok()?.unwrap_or_default();
    let pos_items = cg_mission::parse_pos(&pos_bytes).unwrap_or_default();
    let inf = assets
        .extract(&format!("{stem}.INF"))
        .ok()
        .flatten()
        .map(|bytes| cg_mission::parse_inf(&cg_mission::decode_oracle_text_bytes(&bytes)));
    let jim = assets
        .extract(&format!("{stem}.JIM"))
        .ok()
        .flatten()
        .and_then(|bytes| cg_mission::parse_jim(&bytes).ok());
    let ord = assets
        .extract(&format!("{stem}.ORD"))
        .ok()
        .flatten()
        .and_then(|bytes| cg_mission::parse_ord_bytes(&bytes).ok());
    let doc = MissionDocument::from_parts(
        stem,
        &mission,
        &pos_items,
        inf.as_ref(),
        jim.as_ref(),
        ord.as_ref(),
    );
    Some((doc, mission, pos_bytes))
}

/// Field-level diff for round-trip diagnostics: walks the two documents'
/// JSON views and reports the first diverging path.
#[cfg(feature = "asset-tests")]
fn first_doc_diff(left_doc: &MissionDocument, right_doc: &MissionDocument) -> String {
    fn walk(path: &str, value_a: &serde_json::Value, value_b: &serde_json::Value, out: &mut Vec<String>) {
        if out.len() >= 3 {
            return;
        }
        match (value_a, value_b) {
            (serde_json::Value::Object(map_a), serde_json::Value::Object(map_b)) => {
                for (key, val_a) in map_a {
                    walk(&format!("{path}.{key}"), val_a, map_b.get(key).unwrap_or(&serde_json::Value::Null), out);
                }
                for key in map_b.keys().filter(|key| !map_a.contains_key(*key)) {
                    out.push(format!("{path}.{key}: only in b = {}", map_b[key]));
                }
            }
            (serde_json::Value::Array(items_a), serde_json::Value::Array(items_b)) => {
                if items_a.len() != items_b.len() {
                    out.push(format!("{path}: array len {} vs {}", items_a.len(), items_b.len()));
                    return;
                }
                for (index, (val_a, val_b)) in items_a.iter().zip(items_b).enumerate() {
                    walk(&format!("{path}[{index}]"), val_a, val_b, out);
                }
            }
            (serde_json::Value::String(text_a), serde_json::Value::String(text_b)) if text_a != text_b => {
                let diff_index = text_a
                    .chars()
                    .zip(text_b.chars())
                    .position(|(char_a, char_b)| char_a != char_b)
                    .unwrap_or_else(|| text_a.len().min(text_b.len()));
                out.push(format!(
                    "{path}: len {} vs {}; diverges@{diff_index}: a={:?} b={:?}",
                    text_a.len(),
                    text_b.len(),
                    &text_a[diff_index..text_a.len().min(diff_index + 40)],
                    &text_b[diff_index..text_b.len().min(diff_index + 40)],
                ));
            }
            _ if value_a != value_b => out.push(format!("{path}: {value_a} vs {value_b}")),
            _ => {}
        }
    }
    let (json_a, json_b) = (
        serde_json::to_value(left_doc).unwrap(),
        serde_json::to_value(right_doc).unwrap(),
    );
    let mut out = Vec::new();
    walk("$", &json_a, &json_b, &mut out);
    out.join("; ")
}

#[cfg(feature = "asset-tests")]
fn reparse_doc(doc: &MissionDocument) -> MissionDocument {
    let mis_text = cg_mission_edit::serialize::serialize_mis(doc);
    let mission = cg_mission::parse(&mis_text).expect("serialized .MIS re-parses");
    let pos_bytes = cg_mission_edit::serialize::serialize_pos(doc);
    let pos_items = cg_mission::parse_pos(&pos_bytes).expect("serialized .POS re-parses");
    let inf = cg_mission::parse_inf(&cg_mission_edit::serialize::serialize_inf(doc));
    let jim_bytes = cg_mission_edit::serialize::serialize_jim(doc).expect("serialized .JIM encodes");
    let jim = cg_mission::parse_jim(&jim_bytes).ok();
    let ord_text = cg_mission_edit::serialize::serialize_ord(doc).expect("ORD serializes");
    let ord = cg_mission::parse_ord(&ord_text).ok();
    MissionDocument::from_parts(
        &doc.stem,
        &mission,
        &pos_items,
        Some(&inf),
        jim.as_ref(),
        ord.as_ref(),
    )
}

#[cfg(feature = "asset-tests")]
#[test]
fn retail_missions_round_trip_lossless() {
    let Some(mut resource) = open_pff("Resource.pff") else { return };
    let mut cgold = open_pff("Cgold.pff");
    let mut stems = mission_stems(&resource);
    let mut cgold_stems = cgold.as_ref().map(mission_stems).unwrap_or_default();
    stems.append(&mut cgold_stems);
    assert!(!stems.is_empty(), "no retail missions found");

    let mut failures: Vec<String> = Vec::new();
    let mut checked = 0usize;
    for stem in &stems {
        let in_resource = resource
            .lookup(&format!("{stem}.MIS"))
            .is_some();
        let result = (|| -> Result<(), String> {
            let assets: &mut cg_asset::Pff<std::fs::File> =
                if in_resource { &mut resource } else { cgold.as_mut().unwrap() };
            if SHORT_HEADER_MISSIONS.contains(&stem.as_str()) {
                return Ok(());
            }
            let (doc, _mission, pos_bytes) =
                load_doc(assets, stem).ok_or_else(|| "initial parse failed".to_string())?;

            // .POS is byte-exact: serializing the decoded item stream must
            // reproduce the original bytes verbatim.
            let pos_serialized = cg_mission_edit::serialize::serialize_pos(&doc);
            if pos_serialized != pos_bytes {
                return Err(format!(
                    "POS not byte-exact: {} vs {} bytes",
                    pos_serialized.len(),
                    pos_bytes.len()
                ));
            }

            // Semantic round-trip: re-parsing the serialized bundle must
            // yield the identical document.
            let reparsed_doc = reparse_doc(&doc);
            if reparsed_doc != doc {
                return Err(format!(
                    "document mismatch after re-parse: {}",
                    first_doc_diff(&doc, &reparsed_doc)
                ));
            }

            // Serialize stability: second serialization is byte-identical.
            let mis_first = cg_mission_edit::serialize::serialize_mis(&doc);
            let mis_second = cg_mission_edit::serialize::serialize_mis(&reparsed_doc);
            if mis_first != mis_second {
                return Err("MIS serialization unstable".to_string());
            }
            let inf_first = cg_mission_edit::serialize::serialize_inf(&doc);
            let inf_second = cg_mission_edit::serialize::serialize_inf(&reparsed_doc);
            if inf_first != inf_second {
                return Err("INF serialization unstable".to_string());
            }
            let ord_first = cg_mission_edit::serialize::serialize_ord(&doc).unwrap();
            let ord_second = cg_mission_edit::serialize::serialize_ord(&reparsed_doc).unwrap();
            if ord_first != ord_second {
                return Err("ORD serialization unstable".to_string());
            }
            let jim_first = cg_mission_edit::serialize::serialize_jim(&doc).expect("JIM serializes");
            let jim_second =
                cg_mission_edit::serialize::serialize_jim(&reparsed_doc).expect("JIM re-serializes");
            if jim_first != jim_second {
                return Err("JIM serialization unstable".to_string());
            }
            Ok(())
        })();
        match result {
            Ok(()) => checked += 1,
            Err(e) => failures.push(format!("{stem}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{} mission(s) failed round-trip:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(checked >= 30, "expected to check many retail missions, got {checked}");
}

#[cfg(feature = "asset-tests")]
#[test]
fn retail_missions_static_validate() {
    let Some(mut resource) = open_pff("Resource.pff") else { return };
    let Some(mut cgold) = open_pff("Cgold.pff") else { return };
    let catalog = {
        let mut res_named = NamedAssets::from_pff(&mut resource);
        let mut cg_named = NamedAssets::from_pff(&mut cgold);
        AssetCatalog::from_archives(Some(&mut cg_named), Some(&mut res_named))
    };
    assert!(catalog.missions.len() >= 30, "catalog should list all retail missions");
    assert!(catalog.units.len() >= 50, "catalog should list AI unit templates");
    assert!(!catalog.terrains.is_empty(), "catalog should list terrain sets");

    let mut error_missions = Vec::new();
    for stem in mission_stems(&resource) {
        if SHORT_HEADER_MISSIONS.contains(&stem.as_str()) {
            continue;
        }
        let Some((doc, _, _)) = load_doc(&mut resource, &stem) else {
            error_missions.push(format!("{stem}: did not parse"));
            continue;
        };
        let report = validate_mission(&doc, Some(&catalog), Some(&mut resource), false);
        if report.errors > 0 {
            error_missions.push(format!(
                "{stem}: {} error(s): {}",
                report.errors,
                report
                    .issues
                    .iter()
                    .filter(|issue| issue.severity == "error")
                    .map(|issue| issue.code.clone())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
    }
    assert!(
        error_missions.is_empty(),
        "retail missions must be error-free:\n{}",
        error_missions.join("\n")
    );
}

#[cfg(feature = "asset-tests")]
#[test]
fn retail_mission_sim_smoke_runs_300_ticks() {
    let Some(mut resource) = open_pff("Resource.pff") else { return };
    // C1M1 is the tutorial mission — a representative trigger/object mix.
    let Some((doc, _, _)) = load_doc(&mut resource, "C1M1") else {
        eprintln!("skipping: C1M1 not present");
        return;
    };
    let report = validate_mission(&doc, None, Some(&mut resource), true);
    let smoke = report.sim_smoke.expect("sim smoke ran");
    assert!(smoke.panic.is_none(), "sim panicked: {:?}", smoke.panic);
    assert_eq!(smoke.ticks_run, 300);
    assert!(smoke.player_spawned);
    assert!(smoke.objects_spawned > 0);
    assert!(smoke.final_object_count > 0);
}

#[cfg(feature = "asset-tests")]
#[test]
fn terrain_map_renders_png() {
    let Some(mut resource) = open_pff("Resource.pff") else { return };
    let color = resource
        .extract("c1m1_c.pcx")
        .unwrap()
        .expect("c1m1_c.pcx present");
    let elev = resource
        .extract("c1m1_d.pcx")
        .unwrap()
        .expect("c1m1_d.pcx present");
    let png = render_terrain_map_png(&color, &elev, &MapOptions::default())
        .expect("terrain map renders");
    assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    // Downscaled variant also works and is smaller.
    let small = render_terrain_map_png(
        &color,
        &elev,
        &MapOptions { downscale: 4, ..MapOptions::default() },
    )
    .expect("downscaled render");
    assert!(small.len() < png.len());
}

#[cfg(feature = "asset-tests")]
#[test]
fn unit_preview_renders_3do_assembly() {
    let Some(mut resource) = open_pff("Resource.pff") else { return };
    let pcx = resource
        .extract("c1m1_c.pcx")
        .unwrap()
        .expect("c1m1_c.pcx present");
    let palette = cg_mission_edit::preview::palette_from_image(&pcx).expect("color map palette");
    let mut named_assets = NamedAssets::from_pff(&mut resource);
    let out_dir = game_dir().join("../../analysis/unit-previews");
    let _ = std::fs::create_dir_all(&out_dir);
    let mut rendered = 0usize;
    // A cross-section: helicopter, tank, structure, tree, ordnance-ish.
    for stem in ["APACHE", "TANK", "OILTANK", "OAK4", "TRUCK", "TENT"] {
        let Some(ai_bytes) = named_assets.extract(&format!("{stem}.AI")).ok().flatten() else {
            continue;
        };
        let ai_text = cg_mission::decode_oracle_text_bytes(&ai_bytes);
        let png = cg_mission_edit::preview::render_unit_preview_png(
            &ai_text,
            "green",
            &mut named_assets,
            &palette,
            cg_mission_edit::preview::PreviewView::default(),
        )
        .unwrap_or_else(|err| panic!("{stem} preview: {err}"));
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let _ = std::fs::write(out_dir.join(format!("{stem}.png")), &png);
        rendered += 1;
    }
    assert!(rendered >= 3, "expected several units to preview, got {rendered}");
}

/// Angle sweep over the APACHE preview — diagnostic art for picking the
/// default camera attitude. Each file is named by its yaw/pitch/roll.
#[cfg(feature = "asset-tests")]
#[test]
fn unit_preview_angle_sweep() {
    let Some(mut resource) = open_pff("Resource.pff") else { return };
    let pcx = resource
        .extract("c1m1_c.pcx")
        .unwrap()
        .expect("c1m1_c.pcx present");
    let palette = cg_mission_edit::preview::palette_from_image(&pcx).expect("color map palette");
    let mut named_assets = NamedAssets::from_pff(&mut resource);
    let ai_bytes = named_assets.extract("APACHE.AI").unwrap().expect("APACHE.AI present");
    let ai_text = cg_mission::decode_oracle_text_bytes(&ai_bytes);
    let out_dir = game_dir().join("../../analysis/unit-previews/sweep");
    let _ = std::fs::create_dir_all(&out_dir);
    for (yaw, pitch, roll) in [
        (135.0, 0.0, 0.0),
        (135.0, 22.5, 0.0),
        (135.0, 45.0, 0.0),
        (135.0, 90.0, 0.0),
        (135.0, 0.0, 45.0),
        (135.0, 0.0, -45.0),
        (135.0, 0.0, 90.0),
        (0.0, 0.0, 0.0),
        (45.0, 0.0, 0.0),
        (90.0, 0.0, 0.0),
        (180.0, 0.0, 0.0),
        (270.0, 0.0, 0.0),
    ] {
        let view = cg_mission_edit::preview::PreviewView::from_deg(yaw, pitch, roll);
        let png = cg_mission_edit::preview::render_unit_preview_png(
            &ai_text,
            "green",
            &mut named_assets,
            &palette,
            view,
        )
        .unwrap_or_else(|err| panic!("sweep y{yaw} p{pitch} r{roll}: {err}"));
        let _ = std::fs::write(
            out_dir.join(format!("apache_y{yaw:06.1}_p{pitch:06.1}_r{roll:06.1}.png")),
            &png,
        );
    }
}

#[test]
fn export_zip_and_pff_read_back() {
    let mut doc = MissionDocument {
        stem: "TEST01".into(),
        title: "test".into(),
        ..doc_blank()
    };
    doc.ai_types.push("PLAYER".into());
    let zip = export_zip(&doc).expect("zip export");
    assert_eq!(&zip[..4], &[0x50, 0x4b, 0x03, 0x04]);
    let pff = export_pff(&doc).expect("pff export");
    let cursor = std::io::Cursor::new(pff);
    let mut archive = cg_asset::Pff::open(cursor).expect("written PFF parses");
    assert!(archive.lookup("TEST01.MIS").is_some());
    assert!(archive.lookup("TEST01.POS").is_some());
    let mis = archive.extract("TEST01.MIS").unwrap().unwrap();
    let mission = cg_mission::parse(&cg_mission::decode_oracle_text_bytes(&mis)).unwrap();
    assert_eq!(mission.header.terrain_camo, "green");
}

#[test]
fn export_writes_oracle_text_as_single_bytes() {
    let mut doc = doc_blank();
    doc.ai_types.push("PLAYER".into());
    doc.player_waypoints.push(WaypointDoc { name: "wéy".into(), x: 1, y: 2 });
    doc.briefing.loading_text.push("matériel".into());
    doc.overview.ord_briefing = "matériel".into();
    doc.overview.objectives.push("objectif é".into());
    doc.overview.map_image = "map.pcx".into();
    doc.overview.waypoint_captions.push("cáption".into());
    doc.overview.jim_waypoint_records.push(JimRecordDoc { class: 1, x: 1, y: 1, ordinal: 0 });
    doc.overview.jim_fallback_captions.push("fallback é".into());

    let bundle = cg_mission_edit::serialize::bundle_files(&doc).expect("bundle exports");
    let file_bytes = |extension: &str| {
        bundle
            .files
            .iter()
            .find(|(name, _)| name.ends_with(extension))
            .unwrap_or_else(|| panic!("{extension} present"))
            .1
            .as_slice()
    };
    for extension in [".MIS", ".INF", ".ORD", ".JIM"] {
        let bytes = file_bytes(extension);
        assert!(bytes.contains(&0xe9), "{extension} retains the oracle high byte");
        assert!(
            !bytes.windows(2).any(|window| window == [0xc3, 0xa9]),
            "{extension} must not encode é as UTF-8"
        );
    }

    let mission = cg_mission::parse(&cg_mission::decode_oracle_text_bytes(file_bytes(".MIS")))
        .expect("exported MIS parses");
    assert_eq!(mission.waypoints[0].name, "wéy");
    let inf = cg_mission::parse_inf(&cg_mission::decode_oracle_text_bytes(file_bytes(".INF")));
    assert_eq!(inf.loading_text, ["matériel"]);
    let ord = cg_mission::parse_ord_bytes(file_bytes(".ORD")).expect("exported ORD parses");
    assert_eq!(ord.objectives, ["objectif é"]);
    assert_eq!(ord.waypoint_captions, ["cáption"]);
    // Inspect the fixed caption slot directly so this writer test asserts the
    // emitted bytes independently of parser caption handling.
    let jim_bytes = file_bytes(".JIM");
    let caption_slot = &jim_bytes[19..35];
    let caption_end = caption_slot.iter().position(|byte| *byte == 0).unwrap_or(caption_slot.len());
    assert_eq!(
        cg_mission::decode_oracle_text_bytes(&caption_slot[..caption_end]),
        "fallback é"
    );
}

#[test]
fn export_rejects_unicode_scalars_outside_oracle_byte_range() {
    let mut doc = doc_blank();
    doc.briefing.loading_text.push("snowman ☃".into());
    let err = cg_mission_edit::serialize::bundle_files(&doc).expect_err("non-oracle Unicode must fail");
    match err {
        cg_mission_edit::SerializeError::NonOracleText { field, character } => {
            assert_eq!(field, ".INF");
            assert_eq!(character, '☃');
        }
        other => panic!("unexpected export error: {other}"),
    }
}

#[test]
fn export_rejects_compact_pos_separator_expansion() {
    let mut doc = doc_blank();
    doc.trailing_separators = 1_000_000;
    let err = cg_mission_edit::serialize::bundle_files(&doc)
        .expect_err("huge compact separator counts must fail before allocation");
    assert!(
        matches!(err, cg_mission_edit::SerializeError::ResourceLimit(_)),
        "unexpected export error: {err}"
    );
}

fn doc_blank() -> MissionDocument {
    serde_json::from_str(
        &serde_json::to_string(&MissionDocument {
            stem: "TEST01".into(),
            title: String::new(),
            header: Default::default(),
            ai_types: Vec::new(),
            placements: Vec::new(),
            trailing_separators: 0,
            player_waypoints: Vec::new(),
            npc_routes: Vec::new(),
            wind_segments: Vec::new(),
            trigger_sections: Vec::new(),
            briefing: Default::default(),
            overview: Default::default(),
            next_placement_id: 1,
            palette_stem: None,
        })
        .unwrap(),
    )
    .unwrap()
}

#[test]
fn edit_ops_place_move_delete_and_trigger_validation() {
    let mut doc = doc_blank();
    doc.ai_types = vec!["PLAYER".into(), "TANK".into()];
    let diff = apply_op(
        &mut doc,
        &EditOp::PlaceUnit {
            type_index: 1,
            unit_type: None,
            x: 100 << 19,
            z: 200 << 19,
            alt: 0,
            yaw: 0,
            unit_group: 2,
            team_bits: None,
            route: 0,
            control: 0,
            tier: 0,
            snap: false,
        },
        None,
    )
    .unwrap();
    let placement_id = diff.placement_ids[0];
    apply_op(
        &mut doc,
        &EditOp::MoveUnit { id: placement_id, x: 300 << 19, z: 400 << 19, alt: None, yaw: Some(1) },
        None,
    )
    .unwrap();
    let placement = doc.placement(placement_id).unwrap();
    assert_eq!((placement.x, placement.z, placement.yaw), (300 << 19, 400 << 19, 1));

    // Trigger ops validate compilation.
    let err = apply_op(
        &mut doc,
        &EditOp::AddTrigger { lines: vec!["if".into(), "bogus, 1".into()] },
        None,
    );
    assert!(err.is_err());
    apply_op(
        &mut doc,
        &EditOp::AddTrigger {
            lines: vec!["if".into(), "time, 10".into(), "then".into(), "win".into()],
        },
        None,
    )
    .unwrap();
    assert_eq!(doc.trigger_sections.len(), 1);
    apply_op(&mut doc, &EditOp::DeleteTrigger { rule_index: 0 }, None).unwrap();

    apply_op(&mut doc, &EditOp::DeleteUnit { id: placement_id }, None).unwrap();
    assert!(doc.placement(placement_id).is_none());
}

/// `PlaceUnit` without an explicit `team_bits` defaults the packed
/// override bits from the `.AI` template via the caller's resolver:
/// `bad_team` → 0x40 (Enemy/Red), `good_team` → 0x80 (Friendly/Blue),
/// neither → 0x00 (Neutral). An explicit value — 0 included — wins.
#[test]
fn place_unit_defaults_team_from_ai_template() {
    let place = |team_bits: Option<u8>| EditOp::PlaceUnit {
        type_index: 1,
        unit_type: None,
        x: 0,
        z: 0,
        alt: 0,
        yaw: 0,
        unit_group: 0,
        team_bits,
        route: 0,
        control: 0,
        tier: 0,
        snap: false,
    };
    // Resolver mimics `CatalogUnit::team_override` per stem.
    let team_of = |stem: &str| match stem {
        "TANK" => Some(0x40),
        "APACHE" => Some(0x80),
        _ => Some(0x00),
    };

    let mut doc = doc_blank();
    doc.ai_types = vec!["PLAYER".into(), "TANK".into(), "APACHE".into(), "OILTANK".into()];

    // Unset team_bits → .AI template default (hostile tank).
    let diff = apply_op_with_team(&mut doc, &place(None), None, &team_of).unwrap();
    let placement_id = diff.placement_ids[0];
    assert_eq!(doc.placement(placement_id).unwrap().team_bits, 0x40);

    // Explicit neutral override stays neutral even on a hostile type.
    let diff = apply_op_with_team(&mut doc, &place(Some(0)), None, &team_of).unwrap();
    assert_eq!(doc.placement(diff.placement_ids[0]).unwrap().team_bits, 0x00);

    // Explicit friendly override on the tank.
    let diff = apply_op_with_team(&mut doc, &place(Some(0x80)), None, &team_of).unwrap();
    assert_eq!(doc.placement(diff.placement_ids[0]).unwrap().team_bits, 0x80);

    // A type_index-only placement resolves through ai_types[1] = TANK.
    let mut op = place(None);
    if let EditOp::PlaceUnit { type_index, .. } = &mut op {
        *type_index = 2; // APACHE → friendly
    }
    let diff = apply_op_with_team(&mut doc, &op, None, &team_of).unwrap();
    assert_eq!(doc.placement(diff.placement_ids[0]).unwrap().team_bits, 0x80);

    // No resolver (plain apply_op) → neutral, preserving old behavior.
    let diff = apply_op(&mut doc, &place(None), None).unwrap();
    assert_eq!(doc.placement(diff.placement_ids[0]).unwrap().team_bits, 0x00);
}

#[test]
fn set_mission_meta_updates_mission_type_atomically() {
    let mut doc = doc_blank();
    apply_op(
        &mut doc,
        &EditOp::SetMissionMeta { stem: None, title: None, mission_type: Some(1) },
        None,
    )
    .unwrap();
    assert_eq!(doc.header.mission_type, 1);

    let before = doc.clone();
    let err = apply_op(
        &mut doc,
        &EditOp::SetMissionMeta {
            stem: Some("BADTYP".into()),
            title: Some("invalid type".into()),
            mission_type: Some(2),
        },
        None,
    );
    assert!(err.is_err());
    assert_eq!(doc, before, "failed mission_type validation must not partially apply metadata edits");
}
