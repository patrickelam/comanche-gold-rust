//! Mission REST handlers: catalog listing, CRUD over the custom mission
//! store (with retail Save-As semantics), semantic ops, undo, validation,
//! export, and on-disk bundle saves. Split from `api.rs`; the
//! `pub(crate)` store/bundle helpers are re-exported through `api` for
//! the MCP surface.

use super::{err, S};
use crate::missions::StoreId;
use crate::state::AppState;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use cg_mission_edit::{EditOp, MissionDocument};
use serde::Deserialize;

pub(super) async fn list_missions(State(state): State<S>) -> Json<serde_json::Value> {
    let custom = state.missions.lock().unwrap().list();
    Json(serde_json::json!({
        "retail": state.catalog().missions,
        "custom": custom,
    }))
}

#[derive(Deserialize)]
pub(super) struct NewMission {
    #[serde(default)]
    stem: Option<String>,
    #[serde(default)]
    title: Option<String>,
    /// Terrain-set stem to seed a blank mission on.
    #[serde(default)]
    terrain: Option<String>,
    /// Retail stem to clone.
    #[serde(default)]
    clone: Option<String>,
}

pub(super) async fn create_mission(State(state): State<S>, Json(body): Json<NewMission>) -> Response {
    let doc = if let Some(clone_ref) = &body.clone {
        match state.with_vault(|vault| vault.load_mission_doc(clone_ref)) {
            Some(Ok(mut doc)) => {
                doc.palette_stem = Some(clone_ref.to_ascii_uppercase());
                doc
            }
            Some(Err(error)) => return err(StatusCode::BAD_REQUEST, error),
            None => return err(StatusCode::PRECONDITION_REQUIRED, "assets not mounted"),
        }
    } else {
        let mut doc = MissionDocument {
            stem: body.stem.clone().unwrap_or_else(|| "CUST01".into()).to_ascii_uppercase(),
            title: String::new(),
            ..Default::default()
        };
        doc.ai_types.push("PLAYER".into());
        if let Some(terrain_stem) = &body.terrain {
            let catalog = state.catalog();
            match catalog.terrain(terrain_stem) {
                Some(terrain) => {
                    doc.header.color_map = terrain.color_map.clone();
                    doc.header.elevation_map = terrain.elevation_map.clone();
                    if let Some(character_map) = &terrain.character_map {
                        doc.header.character_map = character_map.clone();
                    }
                    // Prefer the retail mission that ships this terrain —
                    // its stem is guaranteed to have a `_PAL.PCX`.
                    doc.palette_stem = catalog
                        .missions
                        .iter()
                        .find(|mission| mission.terrain_set.eq_ignore_ascii_case(terrain_stem))
                        .map(|mission| mission.stem.to_ascii_uppercase())
                        .or_else(|| Some(terrain_stem.to_ascii_uppercase()));
                }
                None => return err(StatusCode::BAD_REQUEST, format!("terrain {terrain_stem:?} not in catalog")),
            }
        }
        doc
    };
    let mut doc = doc;
    if let Some(stem) = &body.stem {
        doc.stem = stem.to_ascii_uppercase();
    }
    if let Some(title) = &body.title {
        doc.title = title.clone();
    }
    if doc.title.is_empty() {
        doc.title = doc.stem.clone();
    }
    match state.missions.lock().unwrap().insert(doc) {
        Ok(store_id) => Json(serde_json::json!({"id": store_id.to_string()})).into_response(),
        Err(error) => err(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

/// Resolve a `custom:<slug>` or `retail:<stem>` wire ref to a StoreId.
/// Bare slugs are accepted for convenience. Anything the `StoreId`
/// charset can't represent (a bare `retail:` ref, path separators, …)
/// is `None` — and `None` is the *only* representation of "not a
/// writable store mission" downstream.
pub(crate) fn store_id_of(mission_ref: &str) -> Option<StoreId> {
    StoreId::new(mission_ref.strip_prefix("custom:").unwrap_or(mission_ref))
}

pub(crate) fn mission_or_404(state: &AppState, mission_ref: &str) -> Result<MissionDocument, Response> {
    // custom:<id> → store; retail:<stem> → vault.
    if let Some(stem) = mission_ref.strip_prefix("retail:") {
        return state
            .with_vault(|vault| vault.load_mission_doc(stem))
            .ok_or_else(|| err(StatusCode::PRECONDITION_REQUIRED, "assets not mounted"))
            .and_then(|result| result.map_err(|error| err(StatusCode::NOT_FOUND, error)));
    }
    let Some(store_id) = store_id_of(mission_ref) else {
        return Err(err(StatusCode::BAD_REQUEST, "invalid mission id"));
    };
    state
        .missions
        .lock()
        .unwrap()
        .get(&store_id)
        .cloned()
        .ok_or_else(|| err(StatusCode::NOT_FOUND, "mission not found"))
}

/// Resolve a `retail:`/`custom:` mission ref to its editable document.
pub(crate) fn mission_document_pub(state: &AppState, mission_ref: &str) -> Result<MissionDocument, String> {
    mission_or_404(state, mission_ref).map_err(|_| format!("mission {mission_ref} not found"))
}

fn mission_bundle_from_doc(state: &AppState, doc: &MissionDocument) -> Result<Vec<u8>, String> {
    // The client derives the master palette carrier from the mission stem
    // (`<STEM>_PAL.PCX`), which only retail stems ship in the archives.
    // Palette-source candidates, in priority order: the document's explicit
    // `palette_stem`, the mission stem itself (retail docs), then the first
    // retail mission sharing this mission's terrain set — so terrain seeds
    // and documents predating `palette_stem` still get a sensible palette.
    let own_stem = doc.stem.to_ascii_uppercase();
    let terrain_set_stem = cg_mission_edit::terrain_stem(&doc.header.color_map);
    let terrain_match = if terrain_set_stem.is_empty() {
        None
    } else {
        state
            .catalog()
            .missions
            .iter()
            .find(|mission| mission.terrain_set.eq_ignore_ascii_case(&terrain_set_stem))
            .map(|mission| mission.stem.to_ascii_uppercase())
    };
    let mut candidates: Vec<String> = Vec::new();
    if let Some(palette_stem) = &doc.palette_stem {
        candidates.push(palette_stem.to_ascii_uppercase());
    }
    candidates.push(own_stem.clone());
    if let Some(mission_stem) = terrain_match {
        candidates.push(mission_stem);
    }
    candidates.dedup();
    let palette_bytes = candidates.iter().find_map(|stem| {
        let name = format!("{stem}_PAL.PCX");
        state
            .with_vault(|vault| vault.extract(&name).ok().flatten())
            .flatten()
    });
    match palette_bytes {
        Some(bytes) => cg_mission_edit::export_zip_with_extra(
            doc,
            &[(format!("{own_stem}_PAL.PCX"), bytes)],
        )
        .map_err(|error| error.to_string()),
        None => cg_mission_edit::export_zip(doc).map_err(|error| error.to_string()),
    }
}

/// Resolve a mission ref once and return both its document metadata and
/// servable zip bundle.
pub(crate) fn mission_document_and_bundle_pub(
    state: &AppState,
    mission_ref: &str,
) -> Result<(MissionDocument, Vec<u8>), String> {
    let doc = mission_document_pub(state, mission_ref)?;
    let bundle = mission_bundle_from_doc(state, &doc)?;
    Ok((doc, bundle))
}

pub(super) async fn get_mission(State(state): State<S>, AxumPath(mission_ref): AxumPath<String>) -> Response {
    match mission_or_404(&state, &mission_ref) {
        Ok(doc) => Json(serde_json::to_value(doc).unwrap_or_default()).into_response(),
        Err(response) => response,
    }
}

pub(super) async fn put_mission(
    State(state): State<S>,
    AxumPath(mission_ref): AxumPath<String>,
    Json(doc): Json<MissionDocument>,
) -> Response {
    // Retail missions are read-only: a PUT on `retail:<stem>` is a Save-As —
    // the document is cloned into a new custom mission and its fresh id is
    // returned so the client can switch to the copy.
    if mission_ref.starts_with("retail:") {
        return match state.missions.lock().unwrap().insert(doc) {
            Ok(new_id) => {
                let new_id = new_id.to_string();
                state.broadcast_doc_event(&new_id, "doc");
                Json(serde_json::json!({"ok": true, "id": new_id})).into_response()
            }
            Err(error) => err(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
        };
    }
    let Some(store_id) = store_id_of(&mission_ref) else {
        return err(StatusCode::BAD_REQUEST, "invalid mission id");
    };
    let previous_doc = state.missions.lock().unwrap().get(&store_id).cloned();
    match state.missions.lock().unwrap().put(&store_id, doc) {
        Ok(()) => {
            if let Some(previous_doc) = previous_doc {
                state.push_undo(&store_id.to_string(), previous_doc);
            }
            state.broadcast_doc_event(&store_id.to_string(), "doc");
            Json(serde_json::json!({"ok": true, "id": store_id.to_string()})).into_response()
        }
        Err(error) => err(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

pub(super) async fn delete_mission(State(state): State<S>, AxumPath(mission_ref): AxumPath<String>) -> Response {
    if mission_ref.starts_with("retail:") {
        return err(StatusCode::FORBIDDEN, "retail missions cannot be deleted");
    }
    let Some(store_id) = store_id_of(&mission_ref) else {
        return err(StatusCode::BAD_REQUEST, "invalid mission id");
    };
    if state.missions.lock().unwrap().remove(&store_id) {
        state.clear_undo(&store_id.to_string());
        state.broadcast_doc_event(&store_id.to_string(), "deleted");
        Json(serde_json::json!({"ok": true})).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "mission not found")
    }
}

/// Apply one semantic op against a stored mission. The op may request a
/// terrain snap, which needs the elevation probe from the vault. Editing a
/// `retail:` mission is an implicit Save-As: the retail document is cloned
/// into a new custom mission, the op applies to the copy, and the response
/// carries the new `mission_id`.
pub(super) async fn mission_op(
    State(state): State<S>,
    AxumPath(mission_ref): AxumPath<String>,
    Json(op): Json<EditOp>,
) -> Response {
    let retail = mission_ref.starts_with("retail:");
    let mut doc = if retail {
        match mission_or_404(&state, &mission_ref) {
            Ok(mission_doc) => mission_doc,
            Err(response) => return response,
        }
    } else {
        let Some(store_id) = store_id_of(&mission_ref) else {
            return err(StatusCode::BAD_REQUEST, "invalid mission id");
        };
        let missions = state.missions.lock().unwrap();
        let Some(stored_doc) = missions.get(&store_id).cloned() else {
            return err(StatusCode::NOT_FOUND, "mission not found");
        };
        stored_doc
    };

    // Snapshot for undo before the op mutates the document; retail forks
    // start their copy's history empty.
    let undo_snapshot = if retail { None } else { Some(doc.clone()) };

    // Terrain probe for `snap` ops (needs elevation grid via the vault).
    let needs_snap = matches!(
        op,
        EditOp::PlaceUnit { snap: true, .. } | EditOp::SnapPlacementToTerrain { .. }
    );
    let probe = if needs_snap {
        state
            .with_vault(|vault| vault.clone_source())
            .flatten()
            .map(|mut vault_source| cg_mission_edit::elevation_probe(&doc, Some(&mut *vault_source)))
    } else {
        None
    };
    let probe_i32 = probe.as_ref().map(|probe_fn| |x: i32, z: i32| probe_fn(x, z) as i32);
    let probe_ref = probe_i32.as_ref().map(|probe| probe as &dyn Fn(i32, i32) -> i32);

    // `.AI`-catalog team default for PlaceUnit ops that leave team_bits
    // unset (bad_team → 0x40, good_team → 0x80, else 0x00).
    let catalog = state.catalog();
    let team_of = |stem: &str| catalog.unit(stem).map(|unit| unit.team_override());

    match cg_mission_edit::apply_op_with_team(&mut doc, &op, probe_ref, &team_of) {
        Ok(diff) => {
            let mission_id = if retail {
                match state.missions.lock().unwrap().insert(doc) {
                    Ok(new_id) => new_id.to_string(),
                    Err(error) => return err(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
                }
            } else {
                let store_id = store_id_of(&mission_ref).unwrap(); // validated above
                let store_key = store_id.to_string();
                if let Some(previous_doc) = undo_snapshot {
                    state.push_undo(&store_key, previous_doc);
                }
                let _ = state.missions.lock().unwrap().put(&store_id, doc);
                store_key
            };
            state.broadcast_edit(&mission_id, &diff, "admin");
            state.audit("admin", "admin", &diff.op, Some(mission_id.clone()), diff.summary.clone());
            Json(serde_json::json!({"diff": diff, "mission_id": mission_id})).into_response()
        }
        Err(error) => err(StatusCode::BAD_REQUEST, error.to_string()),
    }
}

/// POST /api/missions/{id}/undo — restore the most recent pre-edit
/// document snapshot recorded by ops/PUTs. Retail ids have no history.
pub(super) async fn undo_mission(State(state): State<S>, AxumPath(mission_ref): AxumPath<String>) -> Response {
    if mission_ref.starts_with("retail:") {
        return err(StatusCode::BAD_REQUEST, "retail missions have no undo history");
    }
    let Some(store_id) = store_id_of(&mission_ref) else {
        return err(StatusCode::BAD_REQUEST, "invalid mission id");
    };
    let undo_key = store_id.to_string();
    let Some(doc) = state.pop_undo(&undo_key) else {
        return err(StatusCode::CONFLICT, "nothing to undo");
    };
    match state.missions.lock().unwrap().put(&store_id, doc) {
        Ok(()) => {
            state.broadcast_doc_event(&undo_key, "doc");
            state.audit("admin", "admin", "undo", Some(undo_key.clone()), "restored pre-edit snapshot".into());
            Json(serde_json::json!({"ok": true})).into_response()
        }
        Err(error) => err(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()),
    }
}

#[derive(Deserialize)]
pub(super) struct ValidateBody {
    #[serde(default)]
    sim_smoke: bool,
}

pub(super) async fn validate(
    State(state): State<S>,
    AxumPath(mission_ref): AxumPath<String>,
    body: Option<Json<ValidateBody>>,
) -> Response {
    let doc = match mission_or_404(&state, &mission_ref) {
        Ok(doc) => doc,
        Err(response) => return response,
    };
    let sim_smoke = body.map(|body| body.sim_smoke).unwrap_or(false);
    let catalog = state.catalog();
    let mut source = state.with_vault(|vault| vault.clone_source()).flatten();
    let report = cg_mission_edit::validate_mission(
        &doc,
        Some(&catalog),
        source.as_mut().map(|source| &mut **source),
        sim_smoke,
    );
    Json(serde_json::to_value(&report).unwrap_or_default()).into_response()
}

/// Download filename for a mission export: `<STEM> - <title>.<ext>`. The
/// title is freeform user text, so characters that are unsafe in a header
/// value or a Windows/macOS/Linux filename are blanked out, whitespace is
/// collapsed, and trailing dots are dropped. Falls back to the bare stem
/// when the title is empty or just repeats the stem.
fn download_filename(doc: &MissionDocument, ext: &str) -> String {
    let stem = doc.stem.to_ascii_uppercase();
    let sanitized: String = doc
        .title
        .chars()
        .map(|ch| {
            if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let title = sanitized.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = title.trim_end_matches('.').trim();
    if title.is_empty() || title.eq_ignore_ascii_case(&stem) {
        format!("{stem}.{ext}")
    } else {
        format!("{stem} - {title}.{ext}")
    }
}

pub(super) async fn export_zip(State(state): State<S>, AxumPath(mission_ref): AxumPath<String>) -> Response {
    let doc = match mission_or_404(&state, &mission_ref) {
        Ok(doc) => doc,
        Err(response) => return response,
    };
    match cg_mission_edit::export_zip(&doc) {
        Ok(bytes) => {
            let filename = download_filename(&doc, "zip");
            (
                [
                    (header::CONTENT_TYPE, "application/zip".to_string()),
                    (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
                ],
                bytes,
            )
                .into_response()
        }
        Err(error) => err(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()),
    }
}

pub(super) async fn export_pff(State(state): State<S>, AxumPath(mission_ref): AxumPath<String>) -> Response {
    let doc = match mission_or_404(&state, &mission_ref) {
        Ok(doc) => doc,
        Err(response) => return response,
    };
    match cg_mission_edit::export_pff(&doc) {
        Ok(bytes) => {
            let filename = download_filename(&doc, "pff");
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                    (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{filename}\"")),
                ],
                bytes,
            )
                .into_response()
        }
        Err(error) => err(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()),
    }
}

/// Save the mission's loose bundle files to `<data>/missions/<id>/` —
/// used by the "Save to Server" button and the `save_mission` MCP tool.
/// Retail ids are refused: writes only ever land in the custom store.
pub(crate) fn save_mission_to_disk_sync(state: &AppState, mission_ref: &str) -> Result<Vec<String>, String> {
    if mission_ref.starts_with("retail:") {
        return Err("retail missions are read-only — clone to a custom mission first".into());
    }
    let Some(store_id) = store_id_of(mission_ref) else {
        return Err(format!("invalid mission id {mission_ref:?}"));
    };
    state.missions.lock().unwrap().save(&store_id)
}

/// POST /api/missions/{id}/save — export the loose `.MIS`/`.POS` bundle +
/// `mission.json` to disk. Ops already persist the doc JSON; this writes
/// the playable bundle the lobby host consumes.
pub(super) async fn save_mission(State(state): State<S>, AxumPath(mission_ref): AxumPath<String>) -> Response {
    match save_mission_to_disk_sync(&state, &mission_ref) {
        Ok(files) => {
            state.broadcast_doc_event(&mission_ref, "saved");
            state.audit("admin", "admin", "save", Some(mission_ref.clone()), format!("{} files", files.len()));
            Json(serde_json::json!({"saved": files})).into_response()
        }
        Err(error) => err(StatusCode::INTERNAL_SERVER_ERROR, error),
    }
}
