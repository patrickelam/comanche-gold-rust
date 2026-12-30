//! Mission validator: static checks plus an optional 300-tick headless
//! `cg_core::Sim` smoke test.
//!
//! Static rules (each a `ValidationIssue`):
//!
//! - `stem-invalid` — stem must be 4–8 ASCII characters (error).
//! - `no-player-type` — `ai_types` must be non-empty; slot 0 is the player
//!   type record (error).
//! - `bad-type-index` — placement type index outside `ai_types` (error).
//! - `unknown-ai` — `.AI` stem not present in the catalog (warning).
//! - `placement-budget` — placements exceed the 2,048-slot table (error).
//!   (Positions are toroidal: the 8,192-cell script space wraps at 2^32,
//!   so every i32 coordinate is legal — retail missions place objects
//!   across the wrap seam deliberately. No out-of-bounds check exists.)
//! - `missing-route` — placement route byte references a non-existent
//!   route-group ordinal (warning).
//! - `route-overflow` — waypoint/route group longer than the compiler's
//!   10-ordinal grid (warning).
//! - `bad-route-letter` — NPC route group letter outside B..P (warning).
//! - `trigger-compile` — trigger section fails `compile_section` (error).
//! - `missing-terrain` — header references absent color/elevation maps
//!   (warning when archives are available).
//!
//! The smoke test builds `cg_core::Sim`, installs the compiled trigger
//! stream and waypoint state, spawns every placement through the same
//! construction path the host uses, spawns a player helicopter, and steps
//! 300 ticks (five seconds of game time) verifying zero panics and a valid
//! initial object table.

use crate::catalog::AssetCatalog;
use crate::document::MissionDocument;
use cg_asset::AssetSource;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationIssue {
    /// `"error"` or `"warning"`.
    pub severity: String,
    /// Stable machine-readable rule code.
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub placement_id: Option<u64>,
}

/// Outcome of the headless `cg_core::Sim` smoke check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SimSmokeResult {
    /// Ticks actually stepped (300 on success, fewer if a panic aborted).
    pub ticks_run: i64,
    pub objects_spawned: usize,
    pub spawn_failures: usize,
    pub player_spawned: bool,
    pub final_object_count: usize,
    /// `Sim::digest()` after the last tick — deterministic state hash.
    pub digest: u64,
    /// Oracle mission-state dword: 0 running, 1 won, 2 ended, 3 lost.
    pub mission_state: i32,
    /// Panic message when the step loop aborted.
    pub panic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub ok: bool,
    pub errors: usize,
    pub warnings: usize,
    pub issues: Vec<ValidationIssue>,
    #[serde(default)]
    pub sim_smoke: Option<SimSmokeResult>,
}

fn issue(severity: &str, code: &str, message: impl Into<String>, placement_id: Option<u64>) -> ValidationIssue {
    ValidationIssue {
        severity: severity.into(),
        code: code.into(),
        message: message.into(),
        placement_id,
    }
}

/// Oracle object-table slot budget.
const OBJECT_TABLE_BUDGET: usize = 2048;
/// Maximum route ordinals per group in the compiled route grid.
const MAX_ROUTE_ORDINALS: usize = 10;
/// Retail Wind Manager row cap (Editor.pdf §4).
const MAX_WIND_GUSTS: usize = 24;

/// Validate a mission document. `catalog` and `assets` are optional:
/// catalog enables unknown-type and missing-terrain checks; `assets`
/// supplies the elevation map used by the sim-smoke terrain probe.
pub fn validate_mission(
    doc: &MissionDocument,
    catalog: Option<&AssetCatalog>,
    mut assets: Option<&mut (dyn AssetSource + 'static)>,
    sim_smoke: bool,
) -> ValidationReport {
    let mut issues = Vec::new();

    if !(4..=8).contains(&doc.stem.len())
        || !doc
            .stem
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        issues.push(issue("error", "stem-invalid", format!("stem {:?} is not 4-8 ASCII characters", doc.stem), None));
    }
    if doc.ai_types.is_empty() {
        issues.push(issue("error", "no-player-type", "ai_types is empty — slot 0 must be the player type record", None));
    }
    if doc.placements.len() > OBJECT_TABLE_BUDGET {
        issues.push(issue(
            "error",
            "placement-budget",
            format!("{} placements exceed the {}-slot object table", doc.placements.len(), OBJECT_TABLE_BUDGET),
            None,
        ));
    }

    for placement in &doc.placements {
        if (placement.type_index as usize) >= doc.ai_types.len() {
            issues.push(issue(
                "error",
                "bad-type-index",
                format!("placement {} references ai_types[{}] but only {} types exist", placement.id, placement.type_index, doc.ai_types.len()),
                Some(placement.id),
            ));
        }
        if placement.route != 0 {
            let group = (placement.route / 10) as u32;
            let ordinal = (placement.route % 10) as usize;
            let exists = if group == 0 {
                doc.player_waypoints.len() > ordinal
            } else {
                let letter = (b'a' + group as u8) as char;
                doc.npc_routes
                    .iter()
                    .find(|route| route.letter.eq_ignore_ascii_case(&letter.to_string()))
                    .map(|route| route.points.len() > ordinal)
                    .unwrap_or(false)
            };
            if !exists {
                issues.push(issue(
                    "warning",
                    "missing-route",
                    format!("placement {} route byte {} references empty route grid ordinal", placement.id, placement.route),
                    Some(placement.id),
                ));
            }
        }
    }

    if doc.player_waypoints.len() > MAX_ROUTE_ORDINALS {
        issues.push(issue(
            "warning",
            "route-overflow",
            format!("{} player waypoints exceed the compiled 10-ordinal route grid", doc.player_waypoints.len()),
            None,
        ));
    }
    for route in &doc.npc_routes {
        let byte = route.letter.bytes().next().unwrap_or(0).to_ascii_lowercase();
        if !(b'b'..=b'p').contains(&byte) {
            issues.push(issue(
                "warning",
                "bad-route-letter",
                format!("NPC route group {:?} is outside the B..P positional range", route.letter),
                None,
            ));
        }
        if route.points.len() > MAX_ROUTE_ORDINALS {
            issues.push(issue(
                "warning",
                "route-overflow",
                format!("route group {} has {} points; the compiled grid holds 10", route.letter, route.points.len()),
                None,
            ));
        }
    }

    if doc.wind_segments.len() > MAX_WIND_GUSTS {
        issues.push(issue(
            "warning",
            "wind-overflow",
            format!("{} wind gusts exceed the retail Wind Manager's {MAX_WIND_GUSTS}-row cap", doc.wind_segments.len()),
            None,
        ));
    }

    // Retail export requirement (Editor.pdf §8): a player object must be
    // placed before a mission can be exported for play. The player object is
    // a placement whose `.AI` move verb is EDIT (e.g. `startpos`) — the
    // oracle's STARTPOS slot registration; `ai_types[0]` (`playxtrm`) is the
    // player *vehicle* template and is never placed itself.
    let has_player = doc.placements.iter().any(|placement| {
        doc.ai_types
            .get(placement.type_index as usize)
            .map(|stem| {
                catalog.map_or_else(
                    || stem.eq_ignore_ascii_case("startpos"),
                    |catalog| {
                        catalog
                            .units
                            .iter()
                            .any(|unit| unit.stem.eq_ignore_ascii_case(stem) && unit.category == "player")
                    },
                )
            })
            .unwrap_or(false)
    });
    if !has_player {
        issues.push(issue(
            "warning",
            "no-player",
            "no player-start (EDIT-type) placement — the retail editor refuses to export a mission without a player object",
            None,
        ));
    }

    for (section_index, section) in doc.trigger_sections.iter().enumerate() {
        if let Err(err) = cg_mission::compile_section(section) {
            issues.push(issue(
                "error",
                "trigger-compile",
                format!("trigger section {section_index} fails to compile: {err}"),
                None,
            ));
        }
    }

    if doc.header.color_map.trim().is_empty() {
        issues.push(issue("warning", "missing-terrain", "header has no color_map", None));
    }
    if doc.header.elevation_map.trim().is_empty() {
        issues.push(issue("warning", "missing-terrain", "header has no elevation_map", None));
    }

    if let Some(catalog) = catalog {
        for stem in &doc.ai_types {
            if catalog.unit(stem).is_none() {
                issues.push(issue(
                    "warning",
                    "unknown-ai",
                    format!("ai type {stem:?} not found in the asset catalog"),
                    None,
                ));
            }
        }
    }
    if let Some(assets) = assets.as_mut().map(|assets| &mut **assets) {
        for (field, name) in [
            ("color_map", doc.header.color_map.trim()),
            ("elevation_map", doc.header.elevation_map.trim()),
        ] {
            if !name.is_empty() && !assets.exists(name) {
                issues.push(issue(
                    "warning",
                    "missing-terrain",
                    format!("header {field} {name:?} not present in the asset archives"),
                    None,
                ));
            }
        }
    }

    let errors = issues.iter().filter(|issue| issue.severity == "error").count();
    let warnings = issues.iter().filter(|issue| issue.severity == "warning").count();
    let mut report = ValidationReport {
        ok: errors == 0,
        errors,
        warnings,
        issues,
        sim_smoke: None,
    };

    if sim_smoke {
        let smoke = run_sim_smoke(doc, assets);
        if let Some(panic_msg) = smoke.panic.as_ref() {
            report.ok = false;
            report.errors += 1;
            report.issues.push(issue(
                "error",
                "sim-panic",
                format!("headless sim panicked: {panic_msg}"),
                None,
            ));
        }
        report.sim_smoke = Some(smoke);
    }
    report
}

/// Decode the mission elevation map into a cell-indexed byte grid, or a
/// flat 1024-cell zero grid when unavailable.
fn elevation_grid(
    doc: &MissionDocument,
    assets: Option<&mut (dyn AssetSource + 'static)>,
) -> (usize, Vec<u8>) {
    let Some(assets) = assets else {
        return (1024, vec![0u8; 1024 * 1024]);
    };
    let name = doc.header.elevation_map.trim();
    if name.is_empty() {
        return (1024, vec![0u8; 1024 * 1024]);
    }
    let Ok(Some(member_bytes)) = assets.extract(name) else {
        return (1024, vec![0u8; 1024 * 1024]);
    };
    let (width, height, pixels) = if member_bytes.starts_with(b"LZP1") {
        match cg_asset::lzp1::decode(&member_bytes) {
            Ok(image) => (image.width, image.height, image.pixels),
            Err(_) => return (1024, vec![0u8; 1024 * 1024]),
        }
    } else {
        match cg_asset::pcx::decode(&member_bytes) {
            Ok(image) => (image.width, image.height, image.pixels),
            Err(_) => return (1024, vec![0u8; 1024 * 1024]),
        }
    };
    if width == height && width > 0 {
        (width, pixels)
    } else {
        (1024, vec![0u8; 1024 * 1024])
    }
}

/// Elevation byte → object-unit altitude per the oracle's `H << S` packing
/// with the readers' `>>3`, i.e. `H << (scale_bits - 3)`.
fn elev_to_alt(byte: u8, scale_bits: i32) -> i64 {
    (i64::from(byte)) << (scale_bits - 3).clamp(0, 24)
}

/// Build an owning terrain-height probe `(x, z) object-units → altitude`
/// from the document's elevation map. Falls back to a flat zero plane when
/// the elevation map is missing or undecodable. The returned closure is
/// `Send + Sync` and self-contained (the grid lives behind an `Arc`).
pub fn elevation_probe(
    doc: &MissionDocument,
    mut assets: Option<&mut (dyn AssetSource + 'static)>,
) -> std::sync::Arc<dyn Fn(i32, i32) -> i64 + Send + Sync> {
    let (map_size, grid) = elevation_grid(doc, assets.as_mut().map(|assets| &mut **assets));
    let scale_bits = doc.header.terrain_scale_bits;
    let grid = std::sync::Arc::new(grid);
    std::sync::Arc::new(move |x: i32, z: i32| -> i64 {
        let map_col = ((i64::from(x) + 0x40000) >> 19).rem_euclid(map_size as i64) as usize;
        let map_row = ((i64::from(z) + 0x40000) >> 19).rem_euclid(map_size as i64) as usize;
        elev_to_alt(grid[map_row * map_size + map_col], scale_bits)
    })
}

/// Spawn a mission object for the smoke test — the same construction path
/// as the host's mission spawner, minus render-model derived extents
/// (fallback collision profiles stand in).
fn spawn_smoke_object(
    sim: &mut cg_core::Sim,
    placement: &crate::document::Placement,
    objtype: &cg_mission::ObjectType,
    ground: i64,
) -> Option<cg_core::ObjectId> {
    let upper_move = objtype.move_verb.to_uppercase();
    let family = cg_mission::move_family(&objtype.move_verb);
    let behavior = if objtype.projectile {
        cg_core::object::Behavior::Projectile
    } else if matches!(upper_move.as_str(), "HELO" | "CHIN" | "COMA") {
        cg_core::object::Behavior::Helicopter
    } else if upper_move == "WING" {
        cg_core::object::Behavior::FixedWing
    } else if family == cg_mission::MoveFamily::GroundVehicle {
        cg_core::object::Behavior::Vehicle
    } else if upper_move == "SOCK" {
        cg_core::object::Behavior::Windsock
    } else {
        cg_core::object::Behavior::Structure
    };
    let collision = cg_core::sim::CollisionProfile::fallback(behavior);
    let template_flags = cg_mission::object_type_flags(objtype);
    let mut flags = 1u32 | template_flags;
    if flags & 0x02 != 0 {
        flags |= u32::from(placement.team_bits) & 0xc0;
    }
    let contact = matches!(upper_move.as_str(), "HELO" | "CHIN" | "WING" | "AIRP" | "EDIT")
        || family == cg_mission::MoveFamily::GroundVehicle
        || behavior == cg_core::object::Behavior::Structure
        || behavior == cg_core::object::Behavior::Windsock;
    let alt = if contact { ground.max(i64::from(placement.alt)) } else { i64::from(placement.alt) };
    let object_id = sim.objects.try_spawn(cg_core::Object {
        generation: 0,
        alive: true,
        behavior,
        unit: Some(cg_mission::UnitRef(u32::from(placement.unit_group))),
        x: i64::from(placement.x),
        z: i64::from(placement.z),
        alt,
        flags,
        damage: 0,
        hull: i64::from(objtype.hit_points),
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: placement.pitch,
        yaw: placement.yaw,
        roll: placement.roll,
        rotor: 0,
        blast_radius: 0,
        dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
    })?;
    sim.objects.write_route_control(object_id, placement.route, placement.control);
    sim.register_object_type(
        object_id,
        cg_core::sim::ObjectTypeRegistration {
            type_index: u32::from(placement.type_index),
            family,
            flags: template_flags,
            hit_points: i64::from(objtype.hit_points),
            object_class: objtype.object_class,
            dead: None,
            upper_extent: collision.upper_extent,
            collision,
            body_attachments: Vec::new(),
            turret_attachments: Vec::new(),
            gun_attachments: Vec::new(),
        },
    );
    sim.configure_object_move_behavior(
        object_id,
        &objtype.move_verb,
        objtype.move_rate,
        objtype.move_control,
        objtype.move_frames,
    );
    if family == cg_mission::MoveFamily::GroundVehicle {
        sim.configure_ground_vehicle(object_id, &objtype.move_verb, placement.route, placement.control);
    }
    if matches!(upper_move.as_str(), "HELO" | "WING") {
        sim.configure_aircraft(object_id, &objtype.move_verb, placement.route, placement.control);
    }
    if behavior == cg_core::object::Behavior::FixedWing {
        sim.register_wingman_object(object_id);
    }
    Some(object_id)
}

fn run_sim_smoke(
    doc: &MissionDocument,
    mut assets: Option<&mut (dyn AssetSource + 'static)>,
) -> SimSmokeResult {
    let probe = elevation_probe(doc, assets.as_mut().map(|assets| &mut **assets));
    let ground = |x: i32, z: i32| probe(x, z);

    let theater = cg_mission::Theater::from_camo(&doc.header.terrain_camo)
        .unwrap_or(cg_mission::Theater::Green);
    let mut types: Vec<Option<cg_mission::ObjectType>> = Vec::with_capacity(doc.ai_types.len());
    for stem in &doc.ai_types {
        let parsed = assets
            .as_mut()
            .and_then(|vault| vault.extract(&format!("{stem}.AI")).ok().flatten())
            .and_then(|ai_bytes| cg_mission::parse_ai(&cg_mission::decode_oracle_text_bytes(&ai_bytes), theater).ok());
        types.push(parsed);
    }

    let mut sim = cg_core::Sim::new();
    let probe_clone = probe.clone();
    sim.flight = Some(cg_core::sim::FlightServices {
        tuning: cg_core::FlightTuning::oracle(),
        sin_table: cg_core::SinTable::new(),
        terrain_height: Box::new(move |x, z| probe_clone(x, z) as i32),
        terrain_character: None,
    });
    let probe_ground = probe.clone();
    sim.ground_contact_height = Some(Box::new(move |x, z| probe_ground(x, z) as i32));
    let probe_avoid = probe.clone();
    sim.terrain_avoidance_height = Some(Box::new(move |x, z| probe_avoid(x, z) as i32));
    sim.wind_segments = doc
        .wind_segments
        .iter()
        .map(|segment| cg_mission::WindSegment {
            start: segment.start,
            stop: segment.stop,
            heading: ((segment.heading as u32) & 0xff) << 0x18,
            speed: segment.speed,
        })
        .collect();
    sim.player_waypoints = doc
        .player_waypoints
        .iter()
        .map(|waypoint| (i64::from(waypoint.x) << 19, i64::from(waypoint.y) << 19))
        .collect();
    sim.npc_waypoints = doc
        .npc_routes
        .iter()
        .filter_map(|route| {
            route
                .letter
                .bytes()
                .next()
                .map(|letter_byte| (letter_byte.to_ascii_lowercase(), route.points.iter().map(|(x, y)| (i64::from(*x) << 19, i64::from(*y) << 19)).collect()))
        })
        .collect();
    if let Some(section) = doc.trigger_sections.first() {
        if let Ok(rules) = cg_mission::compile_section(section) {
            sim.triggers = Some(cg_mission::TriggerRuntime::new(rules));
        }
    }

    // Player: spawn a helicopter at the first EDIT-type placement when one
    // exists, else at the terrain center — the validator only needs a
    // well-formed player slot.
    let mut player_spawned = false;
    let player_start = doc
        .placements
        .iter()
        .find(|placement| {
            types
                .get(placement.type_index as usize)
                .and_then(|object_type| object_type.as_ref())
                .map(|object_type| object_type.move_verb.eq_ignore_ascii_case("EDIT"))
                .unwrap_or(false)
        })
        .cloned()
        .or_else(|| doc.placements.first().cloned());
    let (player_x, player_z, player_yaw) = player_start
        .as_ref()
        .map(|placement| (placement.x, placement.z, placement.yaw))
        .unwrap_or((512 << 19, 512 << 19, 0));
    let player_obj = cg_core::Object {
        generation: 0,
        alive: true,
        behavior: cg_core::object::Behavior::Helicopter,
        unit: Some(cg_mission::UnitRef(15)),
        x: i64::from(player_x),
        z: i64::from(player_z),
        alt: ground(player_x, player_z),
        flags: 0xb3,
        damage: 0,
        hull: 500,
        age: 0,
        vx: 0,
        vz: 0,
        vy: 0,
        pitch: 0,
        yaw: player_yaw,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
    };
    if let Some(player_id) = sim.objects.try_spawn_player(player_obj) {
        sim.player = Some(player_id);
        player_spawned = true;
    }

    let mut spawned = 0usize;
    let mut failures = 0usize;
    for placement in &doc.placements {
        let Some(Some(objtype)) = types.get(placement.type_index as usize) else {
            failures += 1;
            continue;
        };
        let ground_alt = ground(placement.x, placement.z);
        match spawn_smoke_object(&mut sim, placement, objtype, ground_alt) {
            Some(_) => spawned += 1,
            None => failures += 1,
        }
    }

    let inputs = cg_core::SimInputs::default();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for _ in 0..300 {
            sim.step(&inputs);
        }
        sim.tick
    }));
    let (ticks, panic_msg) = match result {
        Ok(t) => (t, None),
        Err(payload) => (
            sim.tick,
            Some(
                payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|message| message.to_string()))
                    .unwrap_or_else(|| "non-string panic payload".to_string()),
            ),
        ),
    };

    SimSmokeResult {
        ticks_run: ticks,
        objects_spawned: spawned,
        spawn_failures: failures,
        player_spawned,
        final_object_count: sim.objects.len(),
        digest: sim.digest(),
        mission_state: sim.mission_state,
        panic: panic_msg,
    }
}
