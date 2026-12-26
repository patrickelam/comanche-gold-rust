//! Semantic edit operations over `&mut MissionDocument`.
//!
//! Every operation returns an `EditDiff` — a compact, JSON-serializable
//! record of what changed, suitable for `/ws/editor` broadcast and undo
//! stacks. Operations validate their inputs and leave the document
//! untouched on failure.

use crate::document::{MissionDocument, Placement};

mod triggers;
mod types;

pub use types::{EditDiff, EditOp, OpError};

fn diff(op: &str, summary: impl Into<String>, detail: serde_json::Value) -> EditDiff {
    EditDiff {
        op: op.to_string(),
        placement_ids: Vec::new(),
        summary: summary.into(),
        detail,
    }
}

/// Split one trigger section into its `if`-delimited rules. Returns the
/// line ranges of each rule inside the section.
pub fn split_trigger_rules(section: &[String]) -> Vec<Vec<String>> {
    let mut rules = Vec::new();
    let mut current_rule: Vec<String> = Vec::new();
    for line in section {
        if line.trim().eq_ignore_ascii_case("if") && !current_rule.is_empty() {
            rules.push(std::mem::take(&mut current_rule));
        }
        current_rule.push(line.clone());
    }
    if !current_rule.is_empty() {
        rules.push(current_rule);
    }
    rules
}

/// Apply one semantic edit op. `terrain_probe` (optional) maps `(x, z)`
/// object-position coordinates to surface altitude in the same units — it
/// is only required by `snap` requests. Without a team resolver a
/// `PlaceUnit` with no explicit `team_bits` stores `0x00`; callers that
/// hold the asset catalog should use [`apply_op_with_team`] instead.
pub fn apply_op(
    doc: &mut MissionDocument,
    op: &EditOp,
    terrain_probe: Option<&dyn Fn(i32, i32) -> i32>,
) -> Result<EditDiff, OpError> {
    apply_op_inner(doc, op, terrain_probe, None)
}

/// [`apply_op`] plus a `.AI`-team resolver `stem → packed override bits`
/// (`0x40` hostile / `0x80` friendly / `0x00` neutral). Only consulted
/// when a `PlaceUnit` op leaves `team_bits` unset, so a freshly placed
/// enemy tank or SAM is hostile and targetable without manual toggling.
pub fn apply_op_with_team(
    doc: &mut MissionDocument,
    op: &EditOp,
    terrain_probe: Option<&dyn Fn(i32, i32) -> i32>,
    team_of: &dyn Fn(&str) -> Option<u8>,
) -> Result<EditDiff, OpError> {
    apply_op_inner(doc, op, terrain_probe, Some(team_of))
}

fn apply_op_inner(
    doc: &mut MissionDocument,
    op: &EditOp,
    terrain_probe: Option<&dyn Fn(i32, i32) -> i32>,
    team_of: Option<&dyn Fn(&str) -> Option<u8>>,
) -> Result<EditDiff, OpError> {
    match op {
        EditOp::PlaceUnit {
            type_index,
            unit_type,
            x,
            z,
            alt,
            yaw,
            unit_group,
            team_bits,
            route,
            control,
            tier,
            snap,
        } => {
            // A stem resolves (or appends) the ai_types row; an explicit
            // index alone must already be in range.
            let type_index = if let Some(name) = unit_type {
                let upper = name.to_ascii_uppercase();
                let resolved_index = doc
                    .ai_types
                    .iter()
                    .position(|existing_type| existing_type.eq_ignore_ascii_case(&upper))
                    .unwrap_or_else(|| {
                        doc.ai_types.push(upper);
                        doc.ai_types.len() - 1
                    });
                u8::try_from(resolved_index).map_err(|_| OpError::BadTypeIndex(u8::MAX))?
            } else {
                *type_index
            };
            if (type_index as usize) >= doc.ai_types.len() {
                return Err(OpError::BadTypeIndex(type_index));
            }
            // Team default: an absent `team_bits` resolves through the
            // `.AI` catalog template (bad→0x40, good→0x80, else 0x00);
            // an explicit value — 0 included — is a deliberate override.
            let team_bits = match team_bits {
                Some(bits) => *bits & 0xc0,
                None => {
                    let stem = doc.ai_types[type_index as usize].clone();
                    team_of.and_then(|resolver| resolver(&stem)).unwrap_or(0) & 0xc0
                }
            };
            let alt = if *snap {
                let probe = terrain_probe.ok_or(OpError::MissingTerrainProbe)?;
                probe(*x, *z)
            } else {
                *alt
            };
            let id = doc.next_placement_id.max(1);
            doc.next_placement_id = id + 1;
            doc.placements.push(Placement {
                id,
                type_index,
                unit_group: *unit_group,
                team_bits,
                route: *route,
                control: *control,
                x: *x,
                z: *z,
                alt,
                yaw: *yaw,
                pitch: 0,
                roll: 0,
                tier: *tier,
            });
            let mut edit_diff = diff(
                "place_unit",
                format!("placed type {} at ({x},{z})", doc.ai_types[type_index as usize]),
                serde_json::json!({"id": id, "x": x, "z": z, "alt": alt}),
            );
            edit_diff.placement_ids = vec![id];
            Ok(edit_diff)
        }
        EditOp::MoveUnit { id, x, z, alt, yaw } => {
            let placement = doc.placement_mut(*id).ok_or(OpError::UnknownPlacement(*id))?;
            placement.x = *x;
            placement.z = *z;
            if let Some(alt) = alt {
                placement.alt = *alt;
            }
            if let Some(yaw) = yaw {
                placement.yaw = *yaw;
            }
            let mut edit_diff = diff(
                "move_unit",
                format!("moved placement {id} to ({x},{z})"),
                serde_json::json!({"id": id, "x": x, "z": z}),
            );
            edit_diff.placement_ids = vec![*id];
            Ok(edit_diff)
        }
        EditOp::UpdateUnit {
            id,
            type_index,
            unit_group,
            team_bits,
            route,
            control,
            tier,
            pitch,
            roll,
        } => {
            if let Some(type_index) = type_index {
                if (*type_index as usize) >= doc.ai_types.len() {
                    return Err(OpError::BadTypeIndex(*type_index));
                }
            }
            let placement = doc.placement_mut(*id).ok_or(OpError::UnknownPlacement(*id))?;
            if let Some(value) = type_index {
                placement.type_index = *value;
            }
            if let Some(value) = unit_group {
                placement.unit_group = *value;
            }
            if let Some(value) = team_bits {
                placement.team_bits = *value;
            }
            if let Some(value) = route {
                placement.route = *value;
            }
            if let Some(value) = control {
                placement.control = *value;
            }
            if let Some(value) = tier {
                placement.tier = *value;
            }
            if let Some(value) = pitch {
                placement.pitch = *value;
            }
            if let Some(value) = roll {
                placement.roll = *value;
            }
            let mut edit_diff = diff(
                "update_unit",
                format!("updated placement {id}"),
                serde_json::json!({"id": id}),
            );
            edit_diff.placement_ids = vec![*id];
            Ok(edit_diff)
        }
        EditOp::DeleteUnit { id } => {
            let before = doc.placements.len();
            doc.placements.retain(|placement| placement.id != *id);
            if doc.placements.len() == before {
                return Err(OpError::UnknownPlacement(*id));
            }
            let mut edit_diff = diff(
                "delete_unit",
                format!("deleted placement {id}"),
                serde_json::json!({"id": id}),
            );
            edit_diff.placement_ids = vec![*id];
            Ok(edit_diff)
        }
        EditOp::CloneUnit { id, dx, dz } => {
            let mut placement = doc
                .placement(*id)
                .cloned()
                .ok_or(OpError::UnknownPlacement(*id))?;
            let clone_id = doc.next_placement_id.max(1);
            doc.next_placement_id = clone_id + 1;
            placement.id = clone_id;
            placement.x = placement.x.saturating_add(*dx);
            placement.z = placement.z.saturating_add(*dz);
            doc.placements.push(placement);
            let mut edit_diff = diff(
                "clone_unit",
                format!("cloned placement {id} as {clone_id}"),
                serde_json::json!({"id": clone_id, "source": id, "dx": dx, "dz": dz}),
            );
            edit_diff.placement_ids = vec![clone_id];
            Ok(edit_diff)
        }
        EditOp::SnapPlacementToTerrain { id } => {
            let probe = terrain_probe.ok_or(OpError::MissingTerrainProbe)?;
            let placement = doc.placement_mut(*id).ok_or(OpError::UnknownPlacement(*id))?;
            placement.alt = probe(placement.x, placement.z);
            let alt = placement.alt;
            let mut edit_diff = diff(
                "snap_placement_to_terrain",
                format!("snapped placement {id} to alt {alt}"),
                serde_json::json!({"id": id, "alt": alt}),
            );
            edit_diff.placement_ids = vec![*id];
            Ok(edit_diff)
        }
        EditOp::SetPlayerWaypoints { waypoints } => {
            doc.player_waypoints = waypoints.clone();
            Ok(diff(
                "set_player_waypoints",
                format!("set {} player waypoint(s)", waypoints.len()),
                serde_json::json!({"count": waypoints.len()}),
            ))
        }
        EditOp::SetNpcRoute { letter, points } => {
            let letter_lc = letter.to_ascii_lowercase();
            let byte = letter_lc
                .bytes()
                .next()
                .filter(|letter_byte| (b'b'..=b'p').contains(letter_byte))
                .ok_or_else(|| OpError::UnknownRoute(letter.clone()))?;
            if let Some(route) = doc
                .npc_routes
                .iter_mut()
                .find(|route| route.letter.eq_ignore_ascii_case(&letter_lc))
            {
                route.points = points.clone();
            } else {
                // Insert keeping B..P positional order — group letters are
                // positional in the serialized file.
                let insert_index = doc
                    .npc_routes
                    .iter()
                    .position(|route| route.letter.bytes().next().map(|letter_byte| letter_byte > byte).unwrap_or(false))
                    .unwrap_or(doc.npc_routes.len());
                doc.npc_routes.insert(
                    insert_index,
                    crate::document::NpcRouteDoc {
                        letter: (byte as char).to_string(),
                        points: points.clone(),
                    },
                );
            }
            Ok(diff(
                "set_npc_route",
                format!("set route {} ({} point(s))", byte as char, points.len()),
                serde_json::json!({"letter": letter_lc, "count": points.len()}),
            ))
        }
        EditOp::AddTrigger { lines } => triggers::add_trigger(doc, lines),
        EditOp::UpdateTrigger { rule_index, lines } => {
            triggers::update_trigger(doc, *rule_index, lines)
        }
        EditOp::DeleteTrigger { rule_index } => triggers::delete_trigger(doc, *rule_index),
        EditOp::SetAtmosphere {
            terrain_camo,
            color_map,
            elevation_map,
            character_map,
            cloud_layer,
            sky_gradient,
            sun_slope,
            cloud_layer_feet,
            terrain_scale_bits,
            gamma,
            saturation,
            rgb,
            snowfall,
            music,
            line_of_sight,
            show_efams,
            fixed_loadout_suppression,
            palette_stem,
        } => {
            let header = &mut doc.header;
            let mut changed = Vec::new();
            macro_rules! set {
                ($field:ident, $value:expr) => {
                    if let Some(value) = $value {
                        header.$field = value.clone();
                        changed.push(stringify!($field));
                    }
                };
            }
            set!(terrain_camo, terrain_camo);
            set!(color_map, color_map);
            set!(elevation_map, elevation_map);
            set!(character_map, character_map);
            set!(cloud_layer, cloud_layer);
            set!(sky_gradient, sky_gradient);
            set!(sun_slope, sun_slope);
            set!(cloud_layer_feet, cloud_layer_feet);
            set!(terrain_scale_bits, terrain_scale_bits);
            set!(gamma, gamma);
            set!(saturation, saturation);
            set!(rgb, rgb);
            set!(snowfall, snowfall);
            set!(music, music);
            set!(line_of_sight, line_of_sight);
            set!(show_efams, show_efams);
            set!(fixed_loadout_suppression, fixed_loadout_suppression);
            if let Some(palette_value) = palette_stem {
                let trimmed_stem = palette_value.trim();
                doc.palette_stem = if trimmed_stem.is_empty() {
                    None
                } else {
                    Some(trimmed_stem.to_ascii_uppercase())
                };
                changed.push("palette_stem");
            }
            Ok(diff(
                "set_atmosphere",
                format!("atmosphere updated: {}", changed.join(", ")),
                serde_json::json!({"changed": changed}),
            ))
        }
        EditOp::SetLoadoutLimits {
            cannon_rounds,
            rockets,
            stingers,
            hellfire,
            artillery,
            wingmen,
            sidewinders,
        } => {
            let header = &mut doc.header;
            let mut changed = Vec::new();
            macro_rules! set {
                ($field:ident, $value:expr) => {
                    if let Some(value) = $value {
                        header.$field = *value;
                        changed.push(stringify!($field));
                    }
                };
            }
            set!(cannon_rounds, cannon_rounds);
            set!(rockets, rockets);
            set!(stingers, stingers);
            set!(hellfire, hellfire);
            set!(artillery, artillery);
            set!(wingmen, wingmen);
            set!(sidewinders, sidewinders);
            Ok(diff(
                "set_loadout_limits",
                format!("loadout updated: {}", changed.join(", ")),
                serde_json::json!({"changed": changed}),
            ))
        }
        EditOp::SetBriefingText { loading_text, rm_text } => {
            if let Some(lines) = loading_text {
                doc.briefing.loading_text = lines.clone();
            }
            if let Some(map) = rm_text {
                doc.briefing.rm_text = map.clone();
            }
            Ok(diff(
                "set_briefing_text",
                "briefing updated",
                serde_json::json!({
                    "loading_lines": doc.briefing.loading_text.len(),
                    "rm_records": doc.briefing.rm_text.len(),
                }),
            ))
        }
        EditOp::SetWind { segments } => {
            doc.wind_segments = segments.clone();
            Ok(diff(
                "set_wind",
                format!("set {} wind gust(s)", segments.len()),
                serde_json::json!({"count": segments.len()}),
            ))
        }
        EditOp::SetMissionMeta { stem, title, mission_type } => {
            if let Some(mission_type_value) = mission_type {
                if !matches!(*mission_type_value, 0 | 1) {
                    return Err(OpError::InvalidInput(format!(
                        "mission_type must be 0 (co-op) or 1 (melee), got {mission_type_value}"
                    )));
                }
            }
            let mut changed = Vec::new();
            if let Some(stem_value) = stem {
                let trimmed_stem = stem_value.trim();
                if trimmed_stem.is_empty()
                    || trimmed_stem.len() > 8
                    || !trimmed_stem.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
                {
                    return Err(OpError::InvalidInput(format!(
                        "stem must be 1-8 ASCII letters/digits, got {trimmed_stem:?}"
                    )));
                }
                doc.stem = trimmed_stem.to_ascii_uppercase();
                changed.push("stem");
            }
            if let Some(title_value) = title {
                doc.title = title_value.clone();
                changed.push("title");
            }
            if let Some(mission_type_value) = mission_type {
                doc.header.mission_type = *mission_type_value;
                changed.push("mission_type");
            }
            Ok(diff(
                "set_mission_meta",
                format!("mission meta updated: {}", changed.join(", ")),
                serde_json::json!({"stem": doc.stem, "title": doc.title, "mission_type": doc.header.mission_type}),
            ))
        }
    }
}
