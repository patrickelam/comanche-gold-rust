//! Lobby REST handlers: list/create/get/update/delete plus lifecycle
//! (start/stop/restart/kick) and the poll-friendly player feed. Split
//! from `api.rs`; mission bundle resolution lives in `api::missions`.

use super::missions::mission_document_and_bundle_pub;
use super::{err, S};
use crate::lobby::{validate_mode_mission_compatibility, AdminLobbyUpdate, NewLobby};
use crate::proto::Modifiers;
use axum::extract::{Path as AxumPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;

/// Distinguish an absent JSON field (`None`) from explicit null
/// (`Some(None)`) while still decoding objects as `Some(Some(value))`.
fn explicit_optional<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

pub(super) async fn list_lobbies(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"lobbies": state.lobbies.list_json()}))
}

#[derive(Deserialize)]
pub(super) struct NewLobbyBody {
    name: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    min_players: Option<u8>,
    #[serde(default)]
    max_players: Option<u8>,
    #[serde(default)]
    join_password: Option<String>,
    /// `retail:<stem>` or `custom:<id>`.
    mission: String,
    #[serde(default)]
    modifiers: Option<Modifiers>,
    /// Server-authoritative gameplay enhancement locked into START
    /// (`modifiers.custom_flags["enhanced_rockets"]`). Joiners must
    /// advertise the matching capability. Omitted values inherit the
    /// persisted last-used lobby default.
    #[serde(default)]
    enhanced_rockets: Option<bool>,
    /// Server-authoritative cannon fire-control enhancement locked into
    /// START (`modifiers.custom_flags["enhanced_cannon"]`). Joiners must
    /// advertise the matching capability. Omitted values inherit the
    /// persisted last-used lobby default.
    #[serde(default)]
    enhanced_cannon: Option<bool>,
    /// Server-authoritative fire-and-forget Hellfire guidance enhancement
    /// locked into START (`modifiers.custom_flags["enhanced_hellfires"]`).
    /// Joiners must advertise the matching capability. Omitted values inherit
    /// the persisted last-used lobby default.
    #[serde(default)]
    enhanced_hellfires: Option<bool>,
    /// Visual permission: clients may enable their local extended
    /// render-distance preset for this lobby. Omitted values inherit the
    /// persisted last-used lobby default.
    #[serde(default)]
    allow_enhanced_render_distance: Option<bool>,
    /// Gameplay permission: players may select non-Comanche aircraft from
    /// the shared roster. Omitted values inherit the persisted last-used
    /// lobby default.
    #[serde(default)]
    allow_aircraft_selection: Option<bool>,
    /// Creation-time gameplay tuning profile in the `modifiers.tuning` wire
    /// shape. Omitted values inherit the persisted last-used profile; send
    /// null or an all-stock profile to override that inheritance for this
    /// creation. The nested option distinguishes absent from explicit null.
    #[serde(default, deserialize_with = "explicit_optional")]
    gameplay_tuning: Option<Option<serde_json::Value>>,
    /// Compatibility creation field. Empty and `"modern"` select the sole
    /// supported mode; any other value is rejected.
    #[serde(default)]
    sync_mode: Option<String>,
}

pub(super) async fn create_lobby(State(state): State<S>, Json(body): Json<NewLobbyBody>) -> Response {
    let mission_ref = body.mission.clone();
    let (mission_doc, mission_bytes) = match mission_document_and_bundle_pub(&state, &mission_ref) {
        Ok(resolved) => resolved,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    let defaults = state.lobby_defaults();
    let mode = body.mode.unwrap_or_else(|| defaults.mode.clone());
    if let Err(e) = validate_mode_mission_compatibility(&mode, mission_doc.header.mission_type, &mission_ref) {
        return err(StatusCode::BAD_REQUEST, e);
    }
    let tuning_json = match &body.gameplay_tuning {
        Some(explicit) => explicit.as_ref(),
        None => defaults.gameplay_tuning.as_ref(),
    };
    let gameplay_tuning = match crate::lobby::gameplay_tuning_option_from_json(tuning_json) {
        Ok(tuning) => tuning,
        Err(e) => return err(StatusCode::BAD_REQUEST, e),
    };
    match state.lobbies.create(NewLobby {
        name: body.name,
        mode,
        min_players: body.min_players.unwrap_or(defaults.min_players),
        max_players: body.max_players.unwrap_or(defaults.max_players),
        join_password: body.join_password,
        mission_ref,
        mission_bytes,
        mission_type: mission_doc.header.mission_type,
        modifiers: body.modifiers.unwrap_or(defaults.modifiers),
        enhanced_rockets: body.enhanced_rockets.unwrap_or(defaults.enhanced_rockets),
        enhanced_cannon: body.enhanced_cannon.unwrap_or(defaults.enhanced_cannon),
        enhanced_hellfires: body.enhanced_hellfires.unwrap_or(defaults.enhanced_hellfires),
        allow_enhanced_render_distance: body
            .allow_enhanced_render_distance
            .unwrap_or(defaults.allow_enhanced_render_distance),
        allow_aircraft_selection: body
            .allow_aircraft_selection
            .unwrap_or(defaults.allow_aircraft_selection),
        gameplay_tuning,
        sync_mode: body.sync_mode.unwrap_or(defaults.sync_mode),
    }) {
        Ok(lobby) => {
            if let Err(e) = state.remember_lobby_defaults(&lobby) {
                state.lobbies.remove(lobby.id);
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to persist lobby defaults: {e}"),
                );
            }
            state.audit("admin", "admin", "lobby_create", Some(lobby.id.to_string()), lobby.name());
            Json(serde_json::json!({"id": lobby.id})).into_response()
        }
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

pub(super) async fn get_lobby(State(state): State<S>, AxumPath(lobby_id): AxumPath<u32>) -> Response {
    match state.lobbies.get(lobby_id) {
        Some(lobby) => Json(lobby.snapshot_json()).into_response(),
        None => err(StatusCode::NOT_FOUND, "lobby not found"),
    }
}

/// `PUT /api/lobbies/{id}` — partial administrative update of a waiting
/// lobby. Every requested field is validated/resolved before the first
/// lobby mutation, so a multi-field edit either applies as one batch or
/// leaves the lobby unchanged. Enhancement, tuning, name, and mission
/// settings are fixed at START; edits after that point are rejected.
#[derive(Deserialize)]
pub(super) struct UpdateLobbyBody {
    /// Display-name rename while `waiting`. Trimmed, length/character
    /// validated, and unique across live lobbies.
    name: Option<String>,
    /// Lobby-mode edit while `waiting`. Because the mission header remains
    /// the gameplay authority, changing modes normally requires a compatible
    /// mission swap in the same atomic update.
    mode: Option<String>,
    /// Respawn/death ruleset edit while `waiting`; locked into START.
    death_policy: Option<String>,
    enhanced_rockets: Option<bool>,
    enhanced_cannon: Option<bool>,
    enhanced_hellfires: Option<bool>,
    allow_enhanced_render_distance: Option<bool>,
    allow_aircraft_selection: Option<bool>,
    /// Full gameplay tuning profile in the `modifiers.tuning` wire shape
    /// (`{player|allies|enemies: {health, range, ammo, weapons[]}}`).
    /// Validated server-side; a non-stock profile requires every joined
    /// player to advertise the `gameplay_tuning` capability and clears
    /// all ready flags. Send null or an all-stock profile to reset. The
    /// nested option distinguishes an absent field from explicit null.
    #[serde(default, deserialize_with = "explicit_optional")]
    gameplay_tuning: Option<Option<serde_json::Value>>,
    /// Mission swap while `waiting` (`retail:<stem>` / `custom:<id>`).
    /// The servable bundle is rebuilt server-side; every ready flag is
    /// cleared so players reconfirm under the new mission.
    mission: Option<String>,
}

pub(super) async fn update_lobby(
    State(state): State<S>,
    AxumPath(lobby_id): AxumPath<u32>,
    Json(body): Json<UpdateLobbyBody>,
) -> Response {
    let Some(lobby) = state.lobbies.get(lobby_id) else {
        return err(StatusCode::NOT_FOUND, "lobby not found");
    };
    // Reject running lobbies up front so a request carrying both an
    // enhancement toggle and a tuning profile can never half-apply.
    if lobby.is_running() {
        return err(
            StatusCode::CONFLICT,
            "lobby is running — settings are fixed at START",
        );
    }
    // Validate the profile before touching the lobby so a malformed edit
    // leaves the current settings (and ready flags) untouched.
    let tuning = match &body.gameplay_tuning {
        Some(Some(v)) => match crate::lobby::gameplay_tuning_from_json(v) {
            Ok(t) => Some(t),
            Err(e) => return err(StatusCode::BAD_REQUEST, e),
        },
        Some(None) => Some(cg_core::sim::GameplayTuning::stock()),
        None => None,
    };
    // Resolve the mission bundle up front too — an unknown ref must fail
    // before any setting on the lobby mutates.
    let mission_bundle = match &body.mission {
        Some(mref) => match mission_document_and_bundle_pub(&state, mref) {
            Ok((doc, bytes)) => Some((mref.clone(), bytes, doc.header.mission_type)),
            Err(e) => return err(StatusCode::BAD_REQUEST, e),
        },
        None => None,
    };
    if body.mode.is_some() || body.mission.is_some() {
        let mission_type = mission_bundle
            .as_ref()
            .map(|(_, _, mission_type)| *mission_type)
            .unwrap_or_else(|| lobby.mission_type());
        let effective_mode = body
            .mode
            .as_deref()
            .map(str::to_string)
            .unwrap_or_else(|| lobby.mode());
        let effective_mission_ref = body.mission.clone().unwrap_or_else(|| lobby.mission_ref());
        if let Err(e) = validate_mode_mission_compatibility(&effective_mode, mission_type, &effective_mission_ref) {
            return err(StatusCode::BAD_REQUEST, e);
        }
    }
    let updates_gameplay_defaults = body.mode.is_some()
        || body.death_policy.is_some()
        || body.enhanced_rockets.is_some()
        || body.enhanced_cannon.is_some()
        || body.enhanced_hellfires.is_some()
        || body.allow_enhanced_render_distance.is_some()
        || body.allow_aircraft_selection.is_some()
        || body.gameplay_tuning.is_some();
    let update = AdminLobbyUpdate {
        name: body.name,
        mode: body.mode,
        mission: mission_bundle,
        gameplay_tuning: tuning,
        death_policy: body.death_policy,
        enhanced_rockets: body.enhanced_rockets,
        enhanced_cannon: body.enhanced_cannon,
        enhanced_hellfires: body.enhanced_hellfires,
        allow_enhanced_render_distance: body.allow_enhanced_render_distance,
        allow_aircraft_selection: body.allow_aircraft_selection,
    };
    match state.lobbies.update(lobby_id, update) {
        Ok(lobby) => {
            if updates_gameplay_defaults {
                if let Err(e) = state.remember_lobby_defaults(&lobby) {
                    crate::logging::log(&format!(
                        "lobby {:?} (#{lobby_id}) : failed to persist lobby defaults: {e}",
                        lobby.name()
                    ));
                }
            }
            state.audit(
                "admin",
                "admin",
                "lobby_update",
                Some(lobby_id.to_string()),
                format!(
                    "name={:?} mode={} mission={} death_policy={} enhanced_rockets={} enhanced_cannon={} enhanced_hellfires={} allow_enhanced_render_distance={}",
                    lobby.name(),
                    lobby.mode(),
                    lobby.mission_ref(),
                    lobby.death_policy(),
                    lobby.enhanced_rockets(),
                    lobby.enhanced_cannon(),
                    lobby.enhanced_hellfires(),
                    lobby.allow_enhanced_render_distance()
                ),
            );
            Json(lobby.snapshot_json()).into_response()
        }
        Err(e) => {
            let status = if e.contains("running") || e.starts_with("cannot ") {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            };
            err(status, e)
        }
    }
}

pub(super) async fn delete_lobby(State(state): State<S>, AxumPath(lobby_id): AxumPath<u32>) -> Response {
    if state.lobbies.remove(lobby_id) {
        state.audit("admin", "admin", "lobby_delete", Some(lobby_id.to_string()), String::new());
        Json(serde_json::json!({"ok": true})).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "lobby not found")
    }
}

pub(super) async fn start_lobby(State(state): State<S>, AxumPath(lobby_id): AxumPath<u32>) -> Response {
    let Some(lobby) = state.lobbies.get(lobby_id) else {
        return err(StatusCode::NOT_FOUND, "lobby not found");
    };
    if lobby.is_running() {
        return err(StatusCode::CONFLICT, "already running");
    }
    match lobby.start() {
        Ok(()) => Json(serde_json::json!({"ok": true})).into_response(),
        Err(e) => err(StatusCode::BAD_REQUEST, e),
    }
}

pub(super) async fn stop_lobby(State(state): State<S>, AxumPath(lobby_id): AxumPath<u32>) -> Response {
    let Some(lobby) = state.lobbies.get(lobby_id) else {
        return err(StatusCode::NOT_FOUND, "lobby not found");
    };
    lobby.stop();
    state.audit("admin", "admin", "lobby_stop", Some(lobby_id.to_string()), String::new());
    Json(serde_json::json!({"ok": true})).into_response()
}

/// `POST /api/lobbies/{id}/restart` — server-driven mission restart.
/// Stops the epoch, clears player tick/ready state, and returns the lobby to
/// `waiting`; connected players re-ready into a fresh tick-0 `START`. For
/// `custom:` missions the servable bundle is rebuilt from the mission store
/// so edits saved after lobby creation are what (re)joining peers download;
/// retail missions keep their original bundle.
pub(super) async fn restart_lobby(State(state): State<S>, AxumPath(lobby_id): AxumPath<u32>) -> Response {
    let Some(lobby) = state.lobbies.get(lobby_id) else {
        return err(StatusCode::NOT_FOUND, "lobby not found");
    };
    let mission_ref = lobby.mission_ref();
    let new_bundle = if mission_ref.starts_with("custom:") {
        match mission_document_and_bundle_pub(&state, &mission_ref) {
            Ok((doc, bytes)) => Some((bytes, doc.header.mission_type)),
            Err(e) => return err(StatusCode::BAD_REQUEST, e),
        }
    } else {
        None
    };
    if let Err(e) = lobby.restart(new_bundle) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    state.audit("admin", "admin", "lobby_restart", Some(lobby_id.to_string()), lobby.name());
    Json(serde_json::json!({"ok": true, "state": lobby.snapshot_json()["state"]})).into_response()
}

pub(super) async fn kick_player(
    State(state): State<S>,
    AxumPath((lobby_id, slot)): AxumPath<(u32, u8)>,
) -> Response {
    let Some(lobby) = state.lobbies.get(lobby_id) else {
        return err(StatusCode::NOT_FOUND, "lobby not found");
    };
    if lobby.kick(slot) {
        Json(serde_json::json!({"ok": true})).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "no player in that slot")
    }
}

/// `GET /api/lobbies/{id}/players` — cheap poll-friendly roster feed for
/// live viewers (e.g. the web tactical map). Static mission placements come
/// from the mission document itself (`mission_ref` → `GET /api/missions/{ref}`).
pub(super) async fn lobby_players(State(state): State<S>, AxumPath(lobby_id): AxumPath<u32>) -> Response {
    let Some(lobby) = state.lobbies.get(lobby_id) else {
        return err(StatusCode::NOT_FOUND, "lobby not found");
    };
    let snap = lobby.snapshot_json();
    Json(serde_json::json!({
        "lobby_id": lobby_id,
        "state": snap["state"],
        "mission_ref": snap["mission_ref"],
        "players": snap["roster"],
    }))
    .into_response()
}
