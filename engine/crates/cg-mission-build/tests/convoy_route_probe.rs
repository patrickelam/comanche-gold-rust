//! Diagnostic probe for convoy route stalls (circling columns). Loads a
//! mission through the shared `build_mission` construction path, steps the
//! deterministic sim headlessly, and prints each routed mover's slot, unit
//! group, route byte, control byte, position, and hull once per window.
//! Run with `cargo test -p cg-mission-build --release --test convoy_route_probe -- --ignored --nocapture`.

use cg_asset::pff::Pff;
use cg_core::object::Behavior;
use cg_core::{ObjectId, SimInputs};
use cg_mission_build::{build_mission, MissionBuildOptions};
use std::io::BufReader;
use std::path::Path;

#[test]
#[ignore = "focused mission diagnostic"]
fn convoy_route_probe() {
    for mission_stem in ["C8M6", "C9M2"] {
        let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Resource.pff");
        let Ok(file) = std::fs::File::open(&archive) else {
            eprintln!("skipping: {} not present", archive.display());
            return;
        };
        let mut assets = Pff::open(BufReader::new(file)).unwrap();
        let mut options = MissionBuildOptions::default();
        options.install_player_lanes = false;
        let build = build_mission(&mut assets, mission_stem, &options)
            .unwrap_or_else(|error| panic!("{mission_stem} build failed: {error}"));
        let terrain = build.terrain.clone();
        let mut sim = build.sim;

        // Movers are discovered dynamically: LCAC/ship groups spawn mid-
        // mission via triggers, so a spawn-time snapshot misses them.
        let mut movers: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut first_pos: std::collections::HashMap<u32, (i64, i64)> =
            std::collections::HashMap::new();
        eprintln!("{mission_stem} initial objects: {}", sim.objects.iter_indexed().count());
        for (type_index, objtype) in build.spawns.types.iter().enumerate() {
            if let Some(objtype) = objtype {
                let ai_file = build
                    .mission
                    .as_ref()
                    .and_then(|m| m.ai_files.get(type_index))
                    .cloned()
                    .unwrap_or_default();
                eprintln!(
                    "{mission_stem} TYPE {type_index} verb={} name={} file={ai_file}",
                    objtype.move_verb, objtype.display_name
                );
            }
        }

        // Waypoint-group audit: the C9M2 LCAC routes target bytes
        // 100/130/150 = groups k/n/p index 0 - if the mission omits those
        // lists the routed landing craft still cannot move.
        for letter in [b'k', b'n', b'p'] {
            let points = sim
                .npc_waypoints
                .iter()
                .find(|(group, _)| *group == letter)
                .map(|(_, points)| points.len());
            eprintln!(
                "{mission_stem} WAYPOINTS group {} count={:?}",
                letter as char, points
            );
            if let Some((_, points)) = sim
                .npc_waypoints
                .iter()
                .find(|(group, _)| *group == letter)
            {
                for (i, (wx, wz)) in points.iter().enumerate() {
                    eprintln!(
                        "{mission_stem} WP {}{} x={} z={}",
                        letter as char, i, wx, wz
                    );
                }
            }
        }

        // AAA geometry audit: every gun1 emplacement (type 20 ARROW) and
        // every LCAC spawn position, so engagement ranges can be checked
        // against the detection-visibility lane offline.
        for (index, object) in sim.objects.iter_indexed() {
            let id = ObjectId { index, generation: object.generation };
            let type_index = sim.object_type_index(id).unwrap_or(0);
            if matches!(type_index, 20 | 89 | 101) {
                let (_, control) = sim.objects.route_control(id).unwrap_or((0, 0));
                let deg = 2f64.powi(32) / 360.0;
                eprintln!(
                    "{mission_stem} GEO slot={} type={} unit={} x={} z={} flags={:02x} ctl={:02x} yaw={:.1} ai={}",
                    index, type_index,
                    object.unit.map(|u| u.0).unwrap_or(0),
                    object.x, object.z,
                    object.flags, control,
                    object.yaw as f64 / deg,
                    sim.ground_ai_state(id).is_some(),
                );
            }
        }

        // Trigger audit: print every compiled rule whose actions route or
        // activate the landing-craft groups, with full conditions - the
        // no-input probe never routes LCACs, so the gating condition tells
        // whether player progress or a trigger divergence is responsible.
        if let Some(mission) = &build.mission {
            let (rules, mission_count) =
                cg_mission_build::compile_mission_trigger_rules(mission);
            for (ordinal, rule) in rules.iter().enumerate() {
                let routes_lcac = rule.actions.iter().any(|verb| {
                    matches!(
                        verb,
                        cg_mission::Verb::Route { unit, .. }
                            | cg_mission::Verb::SetAi { unit, .. }
                            | cg_mission::Verb::Attack { unit }
                        if matches!(unit.0, 8 | 9 | 17 | 13 | 23)
                    )
                });
                if routes_lcac {
                    eprintln!(
                        "{mission_stem} RULE {ordinal}{} cond={:?} act={:?}",
                        if ordinal < mission_count { "" } else { " (embedded)" },
                        rule.conditions,
                        rule.actions,
                    );
                }
            }
        }

        let mut engage_log: std::collections::HashMap<u32, Option<u32>> =
            std::collections::HashMap::new();
        for tick in 0..21600 {
            // C9M2 engagement probe: the player-proximity triggers never
            // fire in a no-input run, so apply their ROUT effects verbatim
            // (unit 9 -> 100, unit 17 -> 130, unit 8 -> 150) to sail the
            // landing craft through the beach approach.
            if mission_stem == "C9M2" && tick == 99 {
                // Trigger-verbatim mapping: unit 9 -> 100, 17 -> 130, 8 -> 150.
                for (unit, route) in [(9u32, 100i64), (17, 130), (8, 150)] {
                    sim.apply_effect(cg_mission::Effect::Route {
                        unit: cg_mission::UnitRef(unit),
                        route,
                    });
                }
            }
            // Keep the landing craft alive so the beach approach completes
            // regardless of defensive fire - matching the oracle probe's
            // hull top-up so the arrow-scan comparison is valid.
            if mission_stem == "C9M2" {
                let lcacs: Vec<ObjectId> = sim
                    .objects
                    .iter_indexed()
                    .filter(|(_, object)| object.behavior == Behavior::Vehicle)
                    .map(|(index, object)| ObjectId { index, generation: object.generation })
                    .filter(|id| matches!(sim.object_type_index(*id), Some(89) | Some(101)))
                    .collect();
                for id in lcacs {
                    if let Some(obj) = sim.objects.get_mut(id) {
                        obj.hull = 5000;
                    }
                }
            }
            sim.step(&SimInputs::default());
            // AAA engagement audit: log every type-20 arrow's fire-control
            // target with the shooter-target distance in feet. The scan
            // range gate caps legitimate acquisition near 3525 feet, so any
            // engagement beyond that is a divergence.
            if mission_stem == "C9M2" && tick % 16 == 15 {
                for (index, object) in sim.objects.iter_indexed() {
                    let id = ObjectId { index, generation: object.generation };
                    if sim.object_type_index(id).unwrap_or(0) != 20 {
                        continue;
                    }
                    let target = sim
                        .ground_ai_state(id)
                        .and_then(|state| state.target);
                    let target_index = target.map(|t| t.index);
                    let changed = engage_log.get(&index).copied().unwrap_or(None) != target_index;
                    if target_index.is_none() && !changed {
                        continue;
                    }
                    if !changed && tick % 512 != 511 {
                        continue;
                    }
                    engage_log.insert(index, target_index);
                    if let Some(tid) = target {
                        if let Some(tobj) = sim.objects.get(tid) {
                            let dx = cg_mission::wrapped_position_delta(tobj.x - object.x);
                            let dz = cg_mission::wrapped_position_delta(tobj.z - object.z);
                            let dist_ft =
                                ((dx * dx + dz * dz) as f64).sqrt() / 87381.0;
                            let ttype = sim.object_type_index(tid).unwrap_or(0);
                            eprintln!(
                                "{mission_stem} ENGAGE t={} arrow={} target={} ttype={} dist_ft={dist_ft:.0} arrowcell=({:.0},{:.0})",
                                tick + 1,
                                index,
                                tid.index,
                                ttype,
                                object.x as f64 / 524288.0,
                                object.z as f64 / 524288.0,
                            );
                        }
                    } else if changed {
                        eprintln!("{mission_stem} ENGAGE t={} arrow={} target=NONE", tick + 1, index);
                    }
                }
            }
            // Fine early-window trace for the C8M6 WZ504 column (slots
            // 152-159): oracle comparison shows the convoy recovering from
            // the steep spawn roll within a few hundred ticks, so the
            // divergence onset lives inside tick 1-2400.
            if mission_stem == "C8M6" && tick < 2400 && tick % 12 == 11 {
                for slot in 152u32..160 {
                    let Some(object) = sim
                        .objects
                        .iter_indexed()
                        .find(|(i, _)| *i == slot)
                        .map(|(_, o)| o)
                    else {
                        continue;
                    };
                    let id = ObjectId { index: slot, generation: object.generation };
                    let (route, _) = sim.objects.route_control(id).unwrap_or((0, 0));
                    let deg = 2f64.powi(32) / 360.0;
                    eprintln!(
                        "{mission_stem} FINE t={} slot={} route={route} x={:.2} z={:.2} yaw={:.1} pitch={:.2} roll={:.2} hull={}",
                        tick + 1,
                        slot,
                        object.x as f64 / 524288.0,
                        object.z as f64 / 524288.0,
                        object.yaw as f64 / deg,
                        object.pitch as i32 as f64 / deg,
                        object.roll as i32 as f64 / deg,
                        object.hull,
                    );
                }
            }
            // Track every live vehicle; route byte may arrive later via
            // ROUT/trigger effects, so membership is behavior-based.
            for (index, object) in sim.objects.iter_indexed() {
                if object.behavior == Behavior::Vehicle && movers.insert(index) {
                    first_pos.insert(index, (object.x, object.z));
                    let id = ObjectId { index, generation: object.generation };
                    eprintln!(
                        "{mission_stem} t={} NEW vehicle slot={} unit={} type={} route={:?}",
                        tick + 1,
                        index,
                        object.unit.map(|u| u.0).unwrap_or(0),
                        sim.object_type_index(id).unwrap_or(0),
                        sim.objects.route_control(id).map(|(r, _)| r),
                    );
                }
            }
            if tick % 1200 != 1199 && tick != 21599 {
                continue;
            }
            let movers: Vec<u32> = movers.iter().copied().collect();
            for &index in &movers {
                let Some(object) = sim
                    .objects
                    .iter_indexed()
                    .find(|(i, _)| *i == index)
                    .map(|(_, o)| o)
                else {
                    continue;
                };
                let id = ObjectId {
                    index,
                    generation: object.generation,
                };
                let (route, control) = sim.objects.route_control(id).unwrap_or((0, 0));
                // Distance to the current route waypoint in cells, plus the
                // raw sub-cell position so slow orbiting is visible.
                // `sim.npc_waypoints` already stores host position units
                // (script cell <<19, dword-wrapped). Distance uses the
                // torus-aware delta like the sim's own capture test.
                let (wpos_x, wpos_z) = sim
                    .npc_waypoints
                    .iter()
                    .find(|(letter, _)| {
                        let group = (route as usize) / 10;
                        group != 0 && *letter == b'a' + group as u8
                    })
                    .and_then(|(_, points)| points.get((route as usize) % 10))
                    .copied()
                    .unwrap_or((0, 0));
                let ddx = cg_mission::wrapped_position_delta(wpos_x - object.x);
                let ddz = cg_mission::wrapped_position_delta(wpos_z - object.z);
                let dist = ((ddx * ddx + ddz * ddz) as f64).sqrt() / 524288.0;
                // Terrain gradient probe: height deltas over +/-4 cells
                // along each axis, in the same world units height_world
                // returns, to compare against the slope-steer thresholds.
                let h = |x: i64, z: i64| terrain.direct_height_world(x as i32, z as i32);
                let step = 4i64 << 19;
                let gx = h(object.x + step, object.z) - h(object.x - step, object.z);
                let gz = h(object.x, object.z + step) - h(object.x, object.z - step);
                let h0 = h(object.x, object.z);
                // Nearest live neighbour within 60 cells - column congestion
                // shows up here if avoidance is the stall cause.
                let mut nearest = f64::MAX;
                for (other_index, other) in sim.objects.iter_indexed() {
                    if other_index == index || !other.alive {
                        continue;
                    }
                    let ndx = cg_mission::wrapped_position_delta(other.x - object.x);
                    let ndz = cg_mission::wrapped_position_delta(other.z - object.z);
                    let d = ((ndx * ndx + ndz * ndz) as f64).sqrt() / 524288.0;
                    if d < nearest {
                        nearest = d;
                    }
                }
                let (sx, sz) = first_pos.get(&index).copied().unwrap_or((object.x, object.z));
                let sdx = cg_mission::wrapped_position_delta(object.x - sx);
                let sdz = cg_mission::wrapped_position_delta(object.z - sz);
                let spawn_dist = ((sdx * sdx + sdz * sdz) as f64).sqrt() / 524288.0;
                eprintln!(
                    "{mission_stem} t={} slot={} unit={} type={} behavior={:?} route={route:3} ctl={control:02x} x={:.2} z={:.2} wpx={:.1} wpz={:.1} dist={dist:.1} pitch={} roll={} gx={} gz={} h0={} near={nearest:.1} spawn_d={spawn_dist:.1} yaw={} alive={} hull={}",
                    tick + 1,
                    index,
                    object.unit.map(|u| u.0).unwrap_or(0),
                    sim.object_type_index(id).unwrap_or(0),
                    object.behavior,
                    object.x as f64 / 524288.0,
                    object.z as f64 / 524288.0,
                    wpos_x as f64 / 524288.0,
                    wpos_z as f64 / 524288.0,
                    object.pitch,
                    object.roll,
                    gx,
                    gz,
                    h0,
                    object.yaw,
                    object.alive,
                    object.hull,
                );
            }
        }
        // Slope audit: for every vehicle seen, compute the oracle
        // ground-contact pitch/roll the align helper would write at its
        // first-seen position across a full circle of headings. Reports the
        // minimum |roll| pseudoabs - if it never drops below the 25-degree
        // roll threshold the tracked slope injection spins the hull forever.
        for (index, (sx, sz)) in &first_pos {
            let mut min_roll = u32::MAX;
            let mut min_pitch = u32::MAX;
            for step in 0..256u32 {
                let yaw = step << 24;
                let (_alt, pitch, roll) = cg_core::flight::ground_contact_probe_state(
                    *sx as i32,
                    *sz as i32,
                    yaw,
                    |x, z| terrain.height_world(x, z),
                );
                let pseudoabs = |v: u32| ((v as i32) ^ ((v as i32) >> 31)) as u32;
                let pa = pseudoabs(pitch);
                let ra = pseudoabs(roll);
                min_roll = min_roll.min(ra);
                min_pitch = min_pitch.min(pa);
            }
            if min_roll < u32::MAX {
                eprintln!(
                    "{mission_stem} SLOPE slot={index} min_roll_pseudoabs={min_roll} min_pitch_pseudoabs={min_pitch} thresh_roll=0x11c71c60 thresh_pitch=0x18e38e20"
                );
            }
        }
        let _ = Behavior::Vehicle;
    }
}

/// AAA acquisition-boundary probe: teleports one LCAC along the bearing from
/// far-east arrow slot 392 toward beach waypoint k6 in shrinking distance
/// steps, stepping the sim at each stop until the scan quantum has elapsed.
/// The first acquisition distance is the empirical scan-range boundary for
/// that geometry; the visibility lane caps legitimate acquisition at 3525
/// feet (0x125bfb69 position units), so an acquisition beyond that proves a
/// scan-range divergence.
#[test]
#[ignore = "focused mission diagnostic"]
fn aaa_range_probe() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../game/install/Resource.pff");
    let Ok(file) = std::fs::File::open(&archive) else {
        eprintln!("skipping: {} not present", archive.display());
        return;
    };
    let mut assets = Pff::open(BufReader::new(file)).unwrap();
    let mut options = MissionBuildOptions::default();
    options.install_player_lanes = false;
    let build = build_mission(&mut assets, "C9M2", &options)
        .unwrap_or_else(|error| panic!("C9M2 build failed: {error}"));
    let mut sim = build.sim;

    let find_slot = |sim: &cg_core::Sim, want_index: u32| {
        sim.objects
            .iter_indexed()
            .find(|(i, _)| *i == want_index)
            .map(|(i, o)| ObjectId { index: i, generation: o.generation })
    };
    let Some(arrow) = find_slot(&sim, 392) else {
        eprintln!("arrow slot 392 missing");
        return;
    };
    let Some(lcac) = find_slot(&sim, 286) else {
        eprintln!("lcac slot 286 missing");
        return;
    };
    let (ax, az) = {
        let o = sim.objects.get(arrow).unwrap();
        (o.x, o.z)
    };
    let lcac_alt = sim.objects.get(lcac).unwrap().alt;
    // Bearing from arrow 392 toward beach waypoint k6 (cells 2765,-3254).
    let k6x = 2765i64 * 0x80000;
    let k6z = -3254i64 * 0x80000;
    let dx = (k6x - ax) as f64;
    let dz = (k6z - az) as f64;
    let len = (dx * dx + dz * dz).sqrt();
    let (ux, uz) = (dx / len, dz / len);
    eprintln!(
        "RANGE arrow392 at cells ({:.0},{:.0}) bearing-to-k6 unit=({ux:.3},{uz:.3}) k6dist_ft={:.0}",
        ax as f64 / 524288.0,
        az as f64 / 524288.0,
        len / 87381.0,
    );

    // Controlled-geometry measurement: isolate the test objects first. The
    // five sibling LCACs are shifted far north out of scan/collision range,
    // the arrow is placed in open water in the spawn area, and the test
    // LCAC walks inward from the west (open sea) so no collision partner or
    // closer alternative target corrupts the measurement. The arrow keeps
    // its spawn altitude, so the LOS ray clears the water plane.
    let sibling_ids: Vec<ObjectId> = sim
        .objects
        .iter_indexed()
        .filter(|(index, _)| *index != lcac.index)
        .map(|(index, object)| ObjectId { index, generation: object.generation })
        .filter(|id| matches!(sim.object_type_index(*id).unwrap_or(0), 89 | 101))
        .collect();
    for id in sibling_ids {
        if let Some(obj) = sim.objects.get_mut(id) {
            obj.z -= 2000i64 * 0x80000;
        }
    }
    // Neutralize every other good-team object as a scan target so the arrow
    // can only ever lock the test LCAC: the team bit is the scan-mask key.
    let all_ids: Vec<ObjectId> = sim
        .objects
        .iter_indexed()
        .filter(|(index, _)| *index != lcac.index)
        .map(|(index, object)| ObjectId { index, generation: object.generation })
        .collect();
    for id in all_ids {
        if let Some(obj) = sim.objects.get_mut(id) {
            obj.flags &= !0x80;
        }
    }
    // Authentic-geometry measurement: every arrow keeps its real position.
    // The test LCAC is placed at beach waypoint k6 - where the user saw the
    // engagements - and after a scan quantum we list every arrow that locked
    // it with the shooter-target distance. Legitimate acquisition is capped
    // by the target's detection lane (floor 1075+cap 3525 plus the 325-foot
    // priority bonus) and the hard 4999-foot LOS cutoff.
    let lcac_lane = sim.object_detection_radius(lcac).unwrap_or(0);
    let arrow_lane = sim.object_detection_radius(arrow).unwrap_or(0);
    eprintln!(
        "RANGE lanes: lcac286={} units ({:.0} ft) arrow392={} units ({:.0} ft)",
        lcac_lane,
        lcac_lane as f64 / 87381.0,
        arrow_lane,
        arrow_lane as f64 / 87381.0,
    );
    // Probe several placements in one run: each placement steps a scan
    // quantum, then reports every arrow lock with distance. Positions cover
    // open water due west/northwest of the beach arrows (the sailing
    // approach corridor) plus beach waypoint k6.
    let placements: &[(&str, i64, i64)] = &[
        ("sea-west-of-arrow56-1000ft", 2628i64 * 0x80000 - 1000 * 87381, -3381i64 * 0x80000),
        ("sea-west-of-arrow56-2500ft", 2628i64 * 0x80000 - 2500 * 87381, -3381i64 * 0x80000),
        ("k3-approach", 2656i64 * 0x80000, -3125i64 * 0x80000),
        ("k6-beach", k6x, k6z),
    ];
    // Terrain profile along arrow 56's line of sight to the first sea
    // placement: if coastal terrain rises above the ray, surface-target LOS
    // is physically impossible from that emplacement and zero acquisitions
    // are oracle-faithful. Arrow 56 is the closest beach emplacement.
    if let Some(a56) = find_slot(&sim, 56) {
        let ao = sim.objects.get(a56).unwrap();
        let (sx, sz, salt) = (ao.x, ao.z, ao.alt);
        let tx = 2628i64 * 0x80000 - 1000 * 87381;
        let tz = -3381i64 * 0x80000;
        eprintln!("RANGE LOS arrow56 alt={salt} ({} ft above datum)", salt / 87381);
        for step in 0..=10 {
            let fx = sx + (tx - sx) * step / 10;
            let fz = sz + (tz - sz) * step / 10;
            let th = build.terrain.direct_height_world(fx as i32, fz as i32);
            eprintln!(
                "RANGE LOS sample {step}/10 cell=({:.0},{:.0}) terrain_h={th} ({:.1} ft)",
                fx as f64 / 524288.0,
                fz as f64 / 524288.0,
                th as f64 / 87381.0,
            );
        }
    }
    for (label, px, pz) in placements {
        // Retire every arrow's current lock so each placement rescans.
        // (The oracle unlatches only on invalid/LOS loss; the positions here
        // are far enough apart that a stale lock would fail validity anyway.)
        {
            let obj = sim.objects.get_mut(lcac).unwrap();
            obj.x = *px;
            obj.z = *pz;
        }
        for _ in 0..600 {
            sim.step(&SimInputs::default());
        }
        let lcac_pos = {
            let o = sim.objects.get(lcac).unwrap();
            (o.x, o.z)
        };
        let mut acquisitions = 0;
        for (index, object) in sim.objects.iter_indexed() {
            let id = ObjectId { index, generation: object.generation };
            if sim.object_type_index(id).unwrap_or(0) != 20 {
                continue;
            }
            let target = sim.ground_ai_state(id).and_then(|state| state.target);
            if target.map(|t| t.index) != Some(lcac.index) {
                continue;
            }
            let dx = cg_mission::wrapped_position_delta(lcac_pos.0 - object.x);
            let dz = cg_mission::wrapped_position_delta(lcac_pos.1 - object.z);
            let dist_ft = ((dx * dx + dz * dz) as f64).sqrt() / 87381.0;
            acquisitions += 1;
            eprintln!(
                "RANGE ACQUIRE [{label}] arrow slot={} unit={} dist_ft={dist_ft:.0} cells=({:.0},{:.0})",
                index,
                object.unit.map(|u| u.0).unwrap_or(0),
                object.x as f64 / 524288.0,
                object.z as f64 / 524288.0,
            );
        }
        eprintln!(
            "RANGE placement {label}: lcac at cells ({:.0},{:.0}) acquisitions={acquisitions}",
            lcac_pos.0 as f64 / 524288.0,
            lcac_pos.1 as f64 / 524288.0,
        );
    }
    let _ = lcac_alt;
    let _ = (ux, uz);
}
