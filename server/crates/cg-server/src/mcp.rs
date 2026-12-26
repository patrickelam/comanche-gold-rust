//! MCP endpoint (spec §4.5): Streamable-HTTP JSON-RPC 2.0 on `POST /mcp`
//! authenticated by scoped `cg_mcp_…` Bearer tokens, plus the
//! `cg-server mcp` stdio subcommand (local mode against `--assets`/`--data`,
//! or proxy mode via `--server-url`/`--token`).

use crate::config::TokenRecord;
use crate::proto::Modifiers;
use crate::state::AppState;
use crate::{api, auth, lobby::NewLobby};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use cg_mission_edit::{EditOp, MapMarker, MapOptions, MapOverlay, MapPolyline, MapUnit};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;

const READ: &str = "editor:read";
const WRITE: &str = "editor:write";
const LOBBY: &str = "lobby:admin";

/// Tool table: (name, scope, description). Input schemas are advertised
/// as free-form objects — the tools themselves validate arguments.
fn tool_table() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        ("list_terrains", READ, "List available retail terrain sets and dimensions"),
        ("list_units", READ, "List .AI unit/structure templates and move verbs"),
        ("list_missions", READ, "List retail and custom server missions"),
        ("load_mission", READ, "Return structured MissionDocument JSON for a retail or custom mission"),
        ("render_map_png", READ, "Render a 2D tactical preview PNG (terrain + units + routes + waypoints)"),
        ("validate_mission", READ, "Static validation plus optional 300-tick headless cg-core::Sim smoke test"),
        ("create_mission", WRITE, "Create a custom mission (blank on a terrain set or cloned from retail)"),
        ("place_unit", WRITE, "Add a unit/structure placement (optional terrain-height snap)"),
        ("move_unit", WRITE, "Reposition or rotate an existing placement"),
        ("delete_unit", WRITE, "Remove a placement"),
        ("set_waypoints", WRITE, "Replace player waypoints or an NPC patrol route"),
        ("add_trigger", WRITE, "Append a validated trigger rule"),
        ("set_atmosphere", WRITE, "Configure weather, sky, clouds, terrain scale, default ordnance"),
        ("set_briefing", WRITE, "Update .INF briefing and radio text blocks"),
        ("save_mission", WRITE, "Persist mission files to <data>/missions/<stem>/ for hosting"),
        ("list_lobbies", LOBBY, "List active game lobbies"),
        ("create_lobby", LOBBY, "Create a game lobby for a retail or custom mission; omitted gameplay settings inherit the last-used server defaults"),
        ("update_lobby", LOBBY, "Update a waiting lobby's mode/mission pair and gameplay settings (death policy, enhancements, render distance, aircraft selection, gameplay_tuning)"),
        ("stop_lobby", LOBBY, "Stop a running lobby back to waiting"),
        ("restart_lobby", LOBBY, "Restart a lobby's mission: stop the epoch, refresh the custom mission bundle, return to waiting for a fresh tick-0 start"),
    ]
}

fn scope_of(tool: &str) -> Option<&'static str> {
    tool_table().into_iter().find(|(n, _, _)| *n == tool).map(|(_, s, _)| s)
}

// ---- JSON-RPC plumbing --------------------------------------------------

fn rpc_result(request_id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": request_id, "result": result})
}

fn rpc_error(request_id: &Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": request_id, "error": {"code": code, "message": message.into()}})
}

fn tool_result(v: Value) -> Value {
    json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}]})
}

fn tool_error(msg: impl Into<String>) -> Value {
    json!({"content": [{"type": "text", "text": msg.into()}], "isError": true})
}

/// Dispatch one JSON-RPC request. `scopes` is the verified scope set of
/// the caller; `identity` labels audit entries.
pub fn dispatch(
    state: &Arc<AppState>,
    request: &Value,
    token: Option<&TokenRecord>,
    remote_addr: Option<SocketAddr>,
) -> Option<Value> {
    let method = request.get("method").and_then(|method_value| method_value.as_str()).unwrap_or("");
    let request_id = request.get("id").cloned().unwrap_or(Value::Null);
    let is_notification = request.get("id").is_none();

    if method.starts_with("notifications/") {
        return None;
    }
    let identity = token.map(|record| record.label.clone()).unwrap_or_else(|| "local".into());
    let scopes: &[String] = token.map(|record| record.scopes.as_slice()).unwrap_or(&[]);

    // Opt-in connection logging (`mcp_connection_log` in server.json,
    // toggled via `PUT /api/settings`). `initialize` is the MCP session
    // handshake — the HTTP transport is stateless per POST, so there is
    // no server-visible disconnect to log; the stdio loop logs its EOF.
    if method == "initialize" && state.mcp_connection_log() {
        crate::logging::log(&format!("mcp: client {identity} connected (initialize)"));
    }

    let response = match method {
        "initialize" => rpc_result(
            &request_id,
            json!({
                "protocolVersion": "2025-03-26",
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "cg-server", "version": env!("CARGO_PKG_VERSION")},
            }),
        ),
        "ping" => rpc_result(&request_id, json!({})),
        "tools/list" => {
            let tools: Vec<Value> = tool_table()
                .into_iter()
                .filter(|(_, required_scope, _)| {
                    token.is_none() || scopes.iter().any(|scope| scope == required_scope)
                })
                .map(|(name, _scope, desc)| {
                    json!({
                        "name": name,
                        "description": desc,
                        "inputSchema": {"type": "object", "additionalProperties": true},
                    })
                })
                .collect();
            rpc_result(&request_id, json!({"tools": tools}))
        }
        "tools/call" => {
            let params = request.get("params").cloned().unwrap_or(json!({}));
            let name = params.get("name").and_then(|name_value| name_value.as_str()).unwrap_or("").to_string();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let Some(scope) = scope_of(&name) else {
                return Some(rpc_error(&request_id, -32602, format!("unknown tool {name:?}")));
            };
            // Local stdio mode passes `token: None` and is trusted; HTTP
            // callers must carry the required scope.
            if token.is_some() && !scopes.iter().any(|held_scope| held_scope == scope) {
                return Some(rpc_error(&request_id, -32001, format!("tool {name:?} requires scope {scope}")));
            }
            let tool_outcome = call_tool(state, &name, &args);
            let result = match tool_outcome {
                Ok(CallOut::Json(value)) => {
                    audit_mutating(state, &identity, &name, &args, "ok", remote_addr);
                    tool_result(value)
                }
                Ok(CallOut::Png(bytes)) => {
                    audit_mutating(state, &identity, &name, &args, "png", remote_addr);
                    json!({"content": [{"type": "image", "data": base64::engine::general_purpose::STANDARD.encode(bytes), "mimeType": "image/png"}]})
                }
                Err(err) => {
                    audit_mutating(state, &identity, &name, &args, &format!("error: {err}"), remote_addr);
                    tool_error(err)
                }
            };
            rpc_result(&request_id, result)
        }
        _ => {
            if is_notification {
                return None;
            }
            rpc_error(&request_id, -32601, format!("method {method:?} not found"))
        }
    };
    Some(response)
}

/// Audit mutating calls (everything scoped editor:write / lobby:admin).
fn audit_mutating(
    state: &AppState,
    identity: &str,
    tool: &str,
    args: &Value,
    outcome: &str,
    remote_addr: Option<SocketAddr>,
) {
    let scope = scope_of(tool).unwrap_or("");
    if scope == READ {
        return;
    }
    let subject = args
        .get("mission_id")
        .or_else(|| args.get("id"))
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_string)
                .or_else(|| value.as_u64().map(|number| number.to_string()))
        });
    state.audit_with_metadata(
        "mcp",
        identity,
        tool,
        subject,
        Some(scope),
        remote_addr,
        format!("{outcome} {}", args.get("summary").and_then(|summary| summary.as_str()).unwrap_or("")),
    );
}

enum CallOut {
    Json(Value),
    Png(Vec<u8>),
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(|value| value.as_str())
}

fn call_tool(state: &Arc<AppState>, name: &str, args: &Value) -> Result<CallOut, String> {
    match name {
        "list_terrains" => Ok(CallOut::Json(json!({"terrains": state.catalog().terrains}))),
        "list_units" => {
            let filter_text = arg_str(args, "filter").map(|filter| filter.to_ascii_lowercase());
            let units: Vec<Value> = state
                .catalog()
                .units
                .iter()
                .filter(|unit| {
                    filter_text.as_ref().map(|filter| {
                        unit.stem.to_ascii_lowercase().contains(filter)
                            || unit.move_verb.to_ascii_lowercase().contains(filter)
                            || unit.category.to_ascii_lowercase().contains(filter)
                    }).unwrap_or(true)
                })
                .map(|unit| json!(unit))
                .collect();
            Ok(CallOut::Json(json!({"units": units})))
        }
        "list_missions" => Ok(CallOut::Json(json!({
            "retail": state.catalog().missions,
            "custom": state.missions.lock().unwrap().list(),
        }))),
        "load_mission" => {
            let mission_ref = arg_str(args, "mission_id")
                .or_else(|| arg_str(args, "id"))
                .ok_or("mission_id required")?;
            let doc = api::mission_or_404(state, mission_ref)
                .map_err(|_| format!("mission {mission_ref} not found"))?;
            Ok(CallOut::Json(json!({"mission": doc})))
        }
        "render_map_png" => render_map(state, args),
        "validate_mission" => {
            let mission_ref = arg_str(args, "mission_id")
                .or_else(|| arg_str(args, "id"))
                .ok_or("mission_id required")?;
            let doc = api::mission_or_404(state, mission_ref)
                .map_err(|_| format!("mission {mission_ref} not found"))?;
            let sim_smoke = args.get("sim_smoke").and_then(|value| value.as_bool()).unwrap_or(false);
            let catalog = state.catalog();
            let mut source = state.with_vault(|vault| vault.clone_source()).flatten();
            let report = cg_mission_edit::validate_mission(
                &doc,
                Some(&catalog),
                source.as_mut().map(|source| &mut **source),
                sim_smoke,
            );
            Ok(CallOut::Json(json!(report)))
        }
        "create_mission" => {
            let mut doc = if let Some(clone_mission) = arg_str(args, "clone") {
                state
                    .with_vault(|vault| vault.load_mission_doc(clone_mission))
                    .ok_or("assets not mounted")?
                    .map_err(|err| err)?
            } else {
                let mut doc = cg_mission_edit::MissionDocument {
                    stem: arg_str(args, "stem").unwrap_or("CUST01").to_ascii_uppercase(),
                    title: String::new(),
                    ..Default::default()
                };
                doc.ai_types.push("PLAYER".into());
                if let Some(terrain_stem) = arg_str(args, "terrain") {
                    let catalog = state.catalog();
                    let terrain = catalog.terrain(terrain_stem).ok_or_else(|| format!("terrain {terrain_stem:?} not in catalog"))?;
                    doc.header.color_map = terrain.color_map.clone();
                    doc.header.elevation_map = terrain.elevation_map.clone();
                    if let Some(character_map) = &terrain.character_map {
                        doc.header.character_map = character_map.clone();
                    }
                }
                doc
            };
            if let Some(title) = arg_str(args, "title") {
                doc.title = title.to_string();
            }
            if doc.title.is_empty() {
                doc.title = doc.stem.clone();
            }
            let store_id = state
                .missions
                .lock()
                .unwrap()
                .insert(doc)
                .map_err(|err| err.to_string())?;
            Ok(CallOut::Json(json!({"id": store_id.to_string()})))
        }
        "place_unit" | "move_unit" | "delete_unit" | "set_waypoints" | "add_trigger"
        | "set_atmosphere" | "set_briefing" => mission_edit_tool(state, name, args),
        "save_mission" => {
            let mission_ref = arg_str(args, "mission_id")
                .or_else(|| arg_str(args, "id"))
                .ok_or("mission_id required")?;
            let files = api::save_mission_to_disk_sync(state, mission_ref)?;
            state.broadcast_doc_event(mission_ref, "saved");
            Ok(CallOut::Json(json!({"saved": files})))
        }
        "list_lobbies" => Ok(CallOut::Json(json!({"lobbies": state.lobbies.list_json()}))),
        "create_lobby" => {
            let mission_ref = arg_str(args, "mission")
                .ok_or("mission required (retail:<stem> or custom:<id>)")?
                .to_string();
            let (mission_doc, bytes) = api::mission_document_and_bundle_pub(state, &mission_ref)?;
            let defaults = state.lobby_defaults();
            let mode = arg_str(args, "mode").map(str::to_string).unwrap_or_else(|| defaults.mode.clone());
            crate::lobby::validate_mode_mission_compatibility(
                &mode,
                mission_doc.header.mission_type,
                &mission_ref,
            )?;
            let tuning_json = args.get("gameplay_tuning").or(defaults.gameplay_tuning.as_ref());
            let gameplay_tuning = crate::lobby::gameplay_tuning_option_from_json(tuning_json)?;
            let modifiers = match args.get("modifiers") {
                Some(value) => serde_json::from_value::<Modifiers>(value.clone()).unwrap_or_default(),
                None => defaults.modifiers.clone(),
            };
            let lobby = state.lobbies.create(NewLobby {
                name: arg_str(args, "name").unwrap_or("MCP Lobby").to_string(),
                mode,
                min_players: args
                    .get("min_players")
                    .and_then(|value| value.as_u64())
                    .map(|value| value as u8)
                    .unwrap_or(defaults.min_players),
                max_players: args
                    .get("max_players")
                    .and_then(|value| value.as_u64())
                    .map(|value| value as u8)
                    .unwrap_or(defaults.max_players),
                join_password: arg_str(args, "join_password").map(str::to_string),
                mission_ref,
                mission_bytes: bytes,
                mission_type: mission_doc.header.mission_type,
                modifiers,
                enhanced_rockets: args
                    .get("enhanced_rockets")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(defaults.enhanced_rockets),
                enhanced_cannon: args
                    .get("enhanced_cannon")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(defaults.enhanced_cannon),
                enhanced_hellfires: args
                    .get("enhanced_hellfires")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(defaults.enhanced_hellfires),
                allow_enhanced_render_distance: args
                    .get("allow_enhanced_render_distance")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(defaults.allow_enhanced_render_distance),
                allow_aircraft_selection: args
                    .get("allow_aircraft_selection")
                    .and_then(|value| value.as_bool())
                    .unwrap_or(defaults.allow_aircraft_selection),
                gameplay_tuning,
                sync_mode: arg_str(args, "sync_mode")
                    .map(str::to_string)
                    .unwrap_or_else(|| defaults.sync_mode.clone()),
            })?;
            if let Err(e) = state.remember_lobby_defaults(&lobby) {
                state.lobbies.remove(lobby.id);
                return Err(format!("failed to persist lobby defaults: {e}"));
            }
            Ok(CallOut::Json(json!({"id": lobby.id})))
        }
        "update_lobby" => {
            let lobby_id = args.get("id").and_then(|value| value.as_u64()).ok_or("lobby id required")? as u32;
            let lobby = state.lobbies.get(lobby_id).ok_or("lobby not found")?;
            if lobby.is_running() {
                return Err("lobby is running — settings are fixed at START".into());
            }
            // Validate every requested field before mutation so a malformed
            // multi-field edit leaves the lobby untouched.
            let tuning = match args.get("gameplay_tuning") {
                Some(value) if !value.is_null() => {
                    Some(crate::lobby::gameplay_tuning_from_json(value)?)
                }
                Some(_) => Some(cg_core::sim::GameplayTuning::stock()),
                None => None,
            };
            let mode_update = args.get("mode").and_then(|value| value.as_str()).map(str::to_string);
            let mission_update = match args.get("mission").and_then(|value| value.as_str()) {
                Some(mission_ref) => {
                    let (doc, bytes) = api::mission_document_and_bundle_pub(state, mission_ref)?;
                    Some((mission_ref.to_string(), bytes, doc.header.mission_type))
                }
                None => None,
            };
            if mode_update.is_some() || mission_update.is_some() {
                let mission_type = mission_update
                    .as_ref()
                    .map(|(_, _, mission_type)| *mission_type)
                    .unwrap_or_else(|| lobby.mission_type());
                let effective_mode = mode_update.clone().unwrap_or_else(|| lobby.mode());
                let effective_mission_ref = mission_update
                    .as_ref()
                    .map(|(mission_ref, _, _)| mission_ref.clone())
                    .unwrap_or_else(|| lobby.mission_ref());
                crate::lobby::validate_mode_mission_compatibility(
                    &effective_mode,
                    mission_type,
                    &effective_mission_ref,
                )?;
            }
            let updates_gameplay_defaults = args.get("mode").is_some()
                || args.get("death_policy").is_some()
                || args.get("gameplay_tuning").is_some()
                || args.get("enhanced_rockets").is_some()
                || args.get("enhanced_cannon").is_some()
                || args.get("enhanced_hellfires").is_some()
                || args.get("allow_enhanced_render_distance").is_some()
                || args.get("allow_aircraft_selection").is_some();
            let lobby = state.lobbies.update(lobby_id, crate::lobby::AdminLobbyUpdate {
                mode: mode_update,
                mission: mission_update,
                gameplay_tuning: tuning,
                death_policy: args.get("death_policy").and_then(|value| value.as_str()).map(str::to_string),
                enhanced_rockets: args.get("enhanced_rockets").and_then(|value| value.as_bool()),
                enhanced_cannon: args.get("enhanced_cannon").and_then(|value| value.as_bool()),
                enhanced_hellfires: args.get("enhanced_hellfires").and_then(|value| value.as_bool()),
                allow_enhanced_render_distance: args
                    .get("allow_enhanced_render_distance")
                    .and_then(|value| value.as_bool()),
                allow_aircraft_selection: args
                    .get("allow_aircraft_selection")
                    .and_then(|value| value.as_bool()),
                ..Default::default()
            })?;
            if updates_gameplay_defaults {
                if let Err(e) = state.remember_lobby_defaults(&lobby) {
                    crate::logging::log(&format!(
                        "lobby {:?} (#{lobby_id}) : failed to persist lobby defaults: {e}",
                        lobby.name()
                    ));
                }
            }
            Ok(CallOut::Json(json!({
                "ok": true,
                "mode": lobby.mode(),
                "mission": lobby.mission_ref(),
                "death_policy": lobby.death_policy(),
                "enhanced_rockets": lobby.enhanced_rockets(),
                "enhanced_cannon": lobby.enhanced_cannon(),
                "enhanced_hellfires": lobby.enhanced_hellfires(),
                "allow_enhanced_render_distance": lobby.allow_enhanced_render_distance(),
                "allow_aircraft_selection": lobby.allow_aircraft_selection(),
                "gameplay_tuning": lobby
                    .gameplay_tuning()
                    .map(|tuning| crate::lobby::gameplay_tuning_to_json(&tuning)),
            })))
        }
        "stop_lobby" => {
            let lobby_id = args.get("id").and_then(|value| value.as_u64()).ok_or("lobby id required")? as u32;
            let lobby = state.lobbies.get(lobby_id).ok_or("lobby not found")?;
            lobby.stop();
            Ok(CallOut::Json(json!({"ok": true})))
        }
        "restart_lobby" => {
            let lobby_id = args.get("id").and_then(|value| value.as_u64()).ok_or("lobby id required")? as u32;
            let lobby = state.lobbies.get(lobby_id).ok_or("lobby not found")?;
            // Mirror the REST restart: rebuild the servable bundle for
            // custom missions so post-creation edits are what peers get.
            let mission_ref = lobby.mission_ref();
            let new_bundle = if mission_ref.starts_with("custom:") {
                let (doc, bytes) = api::mission_document_and_bundle_pub(state, &mission_ref)?;
                Some((bytes, doc.header.mission_type))
            } else {
                None
            };
            lobby.restart(new_bundle)?;
            Ok(CallOut::Json(json!({"ok": true, "state": "waiting"})))
        }
        _ => Err(format!("unknown tool {name:?}")),
    }
}

/// Shared mission-op path for the write tools: map tool arguments to an
/// `EditOp`, apply it, persist, broadcast + audit the diff. Editing a
/// `retail:` mission is an implicit Save-As into a new custom mission —
/// retail documents are never overwritten, and the returned `mission_id`
/// names the copy.
fn mission_edit_tool(state: &Arc<AppState>, name: &str, args: &Value) -> Result<CallOut, String> {
    let mission_ref = arg_str(args, "mission_id")
        .or_else(|| arg_str(args, "id"))
        .ok_or("mission_id required")?
        .to_string();
    let retail = mission_ref.starts_with("retail:");
    let mut doc = if retail {
        api::mission_or_404(state, &mission_ref).map_err(|_| format!("mission {mission_ref} not found"))?
    } else {
        let store_id = api::store_id_of(&mission_ref).ok_or_else(|| format!("invalid mission id {mission_ref:?}"))?;
        let missions = state.missions.lock().unwrap();
        missions.get(&store_id).cloned().ok_or_else(|| format!("mission {mission_ref} not found"))?
    };

    let op: EditOp = match name {
        "place_unit" => {
            // Accept either an explicit ai_types index or a unit stem;
            // `unit_type` resolves/appends inside the op itself.
            if args.get("type_index").is_none() && args.get("unit").is_none() {
                return Err("place_unit needs type_index or unit".into());
            }
            let cell_x = args.get("x").and_then(|value| value.as_i64()).ok_or("x required")? as i32;
            let cell_z = args.get("z").and_then(|value| value.as_i64()).ok_or("z required")? as i32;
            EditOp::PlaceUnit {
                type_index: args.get("type_index").and_then(|value| value.as_u64()).unwrap_or(0) as u8,
                unit_type: arg_str(args, "unit").map(str::to_string),
                x: cell_x,
                z: cell_z,
                alt: args.get("alt").and_then(|value| value.as_i64()).unwrap_or(0) as i32,
                yaw: args.get("yaw").and_then(|value| value.as_u64()).unwrap_or(0) as u32,
                unit_group: args.get("unit_group").and_then(|value| value.as_u64()).unwrap_or(0) as u8,
                team_bits: args.get("team_bits").and_then(|value| value.as_u64()).map(|value| value as u8),
                route: args.get("route").and_then(|value| value.as_u64()).unwrap_or(0) as u8,
                control: args.get("control").and_then(|value| value.as_u64()).unwrap_or(0) as u8,
                tier: args.get("tier").and_then(|value| value.as_u64()).unwrap_or(0) as u32,
                snap: args.get("snap").and_then(|value| value.as_bool()).unwrap_or(false),
            }
        }
        "move_unit" => EditOp::MoveUnit {
            id: args.get("placement_id").or_else(|| args.get("placement")).and_then(|value| value.as_u64()).ok_or("placement_id required")?,
            x: args.get("x").and_then(|value| value.as_i64()).ok_or("x required")? as i32,
            z: args.get("z").and_then(|value| value.as_i64()).ok_or("z required")? as i32,
            alt: args.get("alt").and_then(|value| value.as_i64()).map(|value| value as i32),
            yaw: args.get("yaw").and_then(|value| value.as_u64()).map(|value| value as u32),
        },
        "delete_unit" => EditOp::DeleteUnit {
            id: args.get("placement_id").or_else(|| args.get("placement")).and_then(|value| value.as_u64()).ok_or("placement_id required")?,
        },
        "set_waypoints" => match arg_str(args, "route") {
            // NPC route replace when a route letter is given…
            Some(letter) => EditOp::SetNpcRoute {
                letter: letter.to_string(),
                points: serde_json::from_value(args.get("points").cloned().unwrap_or(json!([])))
                    .map_err(|err| format!("points: {err}"))?,
            },
            // …otherwise replace the player waypoint list.
            None => EditOp::SetPlayerWaypoints {
                waypoints: serde_json::from_value(args.get("waypoints").cloned().unwrap_or(json!([])))
                    .map_err(|err| format!("waypoints: {err}"))?,
            },
        },
        "add_trigger" => EditOp::AddTrigger {
            lines: serde_json::from_value(args.get("lines").cloned().unwrap_or(json!([])))
                .map_err(|err| format!("lines: {err}"))?,
        },
        "set_atmosphere" | "set_briefing" => {
            // EditOp is internally tagged: {"op": "set_atmosphere", ...}.
            let mut op_body = args.clone();
            if let Some(object) = op_body.as_object_mut() {
                object.remove("mission_id");
                object.remove("id");
            }
            let tag = if name == "set_atmosphere" { "set_atmosphere" } else { "set_briefing_text" };
            op_body["op"] = json!(tag);
            serde_json::from_value::<EditOp>(op_body)
                .map_err(|err| format!("{name} args: {err}"))?
        }
        _ => return Err(format!("unhandled tool {name}")),
    };

    let needs_snap = matches!(op, EditOp::PlaceUnit { snap: true, .. } | EditOp::SnapPlacementToTerrain { .. });
    let probe = if needs_snap {
        state
            .with_vault(|vault| vault.clone_source())
            .flatten()
            .map(|mut vault_source| cg_mission_edit::elevation_probe(&doc, Some(&mut *vault_source)))
    } else {
        None
    };
    let probe_i32 = probe.as_ref().map(|probe| |x: i32, z: i32| probe(x, z) as i32);
    let probe_ref = probe_i32.as_ref().map(|probe| probe as &dyn Fn(i32, i32) -> i32);

    // `.AI`-catalog team default for PlaceUnit ops that leave team_bits
    // unset (bad_team → 0x40, good_team → 0x80, else 0x00).
    let catalog = state.catalog();
    let team_of = |stem: &str| catalog.unit(stem).map(|unit| unit.team_override());

    // Snapshot for undo before the op mutates the document.
    let undo_snapshot = if retail { None } else { Some(doc.clone()) };

    let diff = cg_mission_edit::apply_op_with_team(&mut doc, &op, probe_ref, &team_of).map_err(|err| err.to_string())?;
    let mission_id = if retail {
        state
            .missions
            .lock()
            .unwrap()
            .insert(doc)
            .map_err(|err| err.to_string())?
            .to_string()
    } else {
        let store_id = api::store_id_of(&mission_ref).ok_or_else(|| format!("invalid mission id {mission_ref:?}"))?;
        let custom_id = store_id.to_string();
        if let Some(pre_op_doc) = undo_snapshot {
            state.push_undo(&custom_id, pre_op_doc);
        }
        state.missions.lock().unwrap().put(&store_id, doc).map_err(|err| err.to_string())?;
        custom_id
    };
    state.broadcast_edit(&mission_id, &diff, "mcp");
    Ok(CallOut::Json(json!({"diff": diff, "mission_id": mission_id})))
}

fn render_map(state: &Arc<AppState>, args: &Value) -> Result<CallOut, String> {
    // Source of map files: a mission id, or a bare terrain stem.
    let (color_name, elev_name, overlay) = if let Some(mission_ref) = arg_str(args, "mission_id") {
        let doc = api::mission_or_404(state, mission_ref).map_err(|_| format!("mission {mission_ref} not found"))?;
        let overlay = build_overlay(state, &doc);
        (doc.header.color_map.clone(), doc.header.elevation_map.clone(), Some(overlay))
    } else if let Some(terrain_stem) = arg_str(args, "terrain") {
        let catalog = state.catalog();
        let terrain = catalog.terrain(terrain_stem).ok_or_else(|| format!("terrain {terrain_stem:?} not in catalog"))?;
        (terrain.color_map.clone(), terrain.elevation_map.clone(), None)
    } else {
        return Err("mission_id or terrain required".into());
    };
    let downscale = args.get("downscale").and_then(|value| value.as_u64()).unwrap_or(1) as u32;
    let png = state
        .with_vault(|vault| {
            let color = vault.extract(&color_name).ok().flatten()?;
            let elev = vault.extract(&elev_name).ok().flatten()?;
            cg_mission_edit::render_terrain_map_png(
                &color,
                &elev,
                &MapOptions { downscale, overlay, ..MapOptions::default() },
            )
            .ok()
        })
        .flatten()
        .ok_or("terrain maps unavailable (assets missing or undecodable)")?;
    Ok(CallOut::Png(png))
}

/// Convert a document's placements/waypoints/routes into map overlay
/// primitives in 1024-cell image space.
fn build_overlay(state: &AppState, doc: &cg_mission_edit::MissionDocument) -> MapOverlay {
    let catalog = state.catalog();
    let mut overlay = MapOverlay::default();
    for placement in &doc.placements {
        // Object positions are 8192 script cells over the 1024-px map.
        let (cell_x, cell_y) = placement.cell(8192);
        let (cell_x, cell_y) = (cell_x / 8, cell_y / 8);
        let unit = doc
            .ai_types
            .get(placement.type_index as usize)
            .and_then(|stem| catalog.unit(stem));
        let (color, outline) = match unit.map(|unit| unit.category.as_str()) {
            Some("player") => ([80, 220, 120], [240, 255, 240]),
            Some("aircraft") => ([120, 190, 255], [230, 245, 255]),
            Some("vehicle") => ([255, 190, 90], [255, 240, 210]),
            Some("ordnance") => ([255, 90, 90], [255, 220, 210]),
            _ => ([220, 220, 220], [250, 250, 250]),
        };
        overlay.units.push(MapUnit {
            x: cell_x as i32,
            y: cell_y as i32,
            yaw: placement.yaw,
            color,
            outline,
            label: doc
                .ai_types
                .get(placement.type_index as usize)
                .cloned()
                .unwrap_or_default(),
        });
    }
    if !doc.player_waypoints.is_empty() {
        overlay.polylines.push(MapPolyline {
            points: doc.player_waypoints.iter().map(|waypoint| (waypoint.x / 8, waypoint.y / 8)).collect(),
            color: [90, 230, 255],
        });
        for waypoint in &doc.player_waypoints {
            overlay.markers.push(MapMarker { x: waypoint.x / 8, y: waypoint.y / 8, color: [90, 230, 255], size: 3 });
        }
    }
    for route in &doc.npc_routes {
        if route.points.is_empty() {
            continue;
        }
        overlay.polylines.push(MapPolyline {
            points: route.points.iter().map(|(x, y)| (*x / 8, *y / 8)).collect(),
            color: [255, 160, 60],
        });
    }
    overlay
}

// ---- HTTP + stdio transports -------------------------------------------

/// `POST /mcp` — Bearer-authenticated JSON-RPC dispatch.
pub async fn http_handler(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(bearer) = auth::bearer_token(&headers) else {
        return (StatusCode::UNAUTHORIZED, "missing bearer token").into_response();
    };
    let Some(token_record) = state.authenticate_bearer(&bearer) else {
        return (StatusCode::UNAUTHORIZED, "invalid token").into_response();
    };
    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "parse error"}})),
        )
            .into_response();
    };
    match dispatch(&state, &request, Some(&token_record), Some(peer)) {
        Some(resp) => axum::Json(resp).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

/// `cg-server mcp` stdio loop: line-delimited JSON-RPC on stdin/stdout.
/// Local mode serves directly from `--assets`/`--data`; `--server-url`
/// proxy mode POSTs each request to the remote `/mcp` with `--token`.
pub fn stdio_loop(state: Option<Arc<AppState>>, proxy: Option<(String, String)>) -> std::io::Result<()> {
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((url, token)) = &proxy {
            match proxy_post(url, token, trimmed) {
                Ok(resp) => {
                    let mut out = stdout.lock();
                    out.write_all(resp.as_bytes())?;
                    out.write_all(b"\n")?;
                    out.flush()?;
                }
                Err(e) => {
                    let err = rpc_error(&Value::Null, -32000, format!("proxy: {e}"));
                    let mut out = stdout.lock();
                    out.write_all(err.to_string().as_bytes())?;
                    out.write_all(b"\n")?;
                    out.flush()?;
                }
            }
            continue;
        }
        let Some(state) = &state else {
            let err = rpc_error(&Value::Null, -32000, "no state and no --server-url");
            let mut out = stdout.lock();
            out.write_all(err.to_string().as_bytes())?;
            out.write_all(b"\n")?;
            out.flush()?;
            continue;
        };
        match serde_json::from_str::<Value>(trimmed) {
            Ok(request) => {
                if let Some(response) = dispatch(state, &request, None, None) {
                    let mut out = stdout.lock();
                    out.write_all(response.to_string().as_bytes())?;
                    out.write_all(b"\n")?;
                    out.flush()?;
                }
            }
            Err(_) => {
                let err = rpc_error(&Value::Null, -32700, "parse error");
                let mut out = stdout.lock();
                out.write_all(err.to_string().as_bytes())?;
                out.write_all(b"\n")?;
                out.flush()?;
            }
        }
    }
    // stdin EOF = the local MCP client's disconnect.
    if let Some(state) = &state {
        if state.mcp_connection_log() {
            crate::logging::log("mcp: local client disconnected (stdin eof)");
        }
    }
    Ok(())
}

/// Minimal blocking HTTP/1.1 POST for proxy mode (localhost admin port —
/// no TLS). Reads one response and returns its body.
fn proxy_post(url: &str, token: &str, body: &str) -> Result<String, String> {
    use std::io::{Read, Write};
    let url = url.trim_end_matches('/');
    let hostport = url
        .strip_prefix("http://")
        .ok_or("proxy supports http:// URLs only")?;
    let mut stream = std::net::TcpStream::connect(hostport).map_err(|err| err.to_string())?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(30))).ok();
    let request_text = format!(
        "POST /mcp HTTP/1.1\r\nHost: {hostport}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(request_text.as_bytes()).map_err(|err| err.to_string())?;
    let mut response_bytes = Vec::new();
    stream.read_to_end(&mut response_bytes).map_err(|err| err.to_string())?;
    let response_text = String::from_utf8_lossy(&response_bytes);
    let Some(header_end) = response_text.find("\r\n\r\n") else {
        return Err("malformed HTTP response".into());
    };
    let response_body = response_text[header_end + 4..].trim();
    // Handle chunked transfer encoding defensively.
    if response_text[..header_end].to_ascii_lowercase().contains("transfer-encoding: chunked") {
        let mut decoded = String::new();
        let mut rest = response_body;
        loop {
            let Some(line_end) = rest.find("\r\n") else { break };
            let Ok(chunk_len) = usize::from_str_radix(rest[..line_end].trim(), 16) else { break };
            if chunk_len == 0 {
                break;
            }
            let copy_len = chunk_len.min(rest.len().saturating_sub(line_end + 2));
            decoded.push_str(&rest[line_end + 2..line_end + 2 + copy_len]);
            let advance = line_end + 2 + chunk_len + 2.min(rest.len());
            rest = &rest[advance..];
        }
        return Ok(decoded);
    }
    Ok(response_body.to_string())
}
