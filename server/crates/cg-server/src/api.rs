//! Axum REST + WebSocket surface (spec §4.4). Routes are split into a
//! public set (health/setup/login) and a session-protected set; `/mcp`
//! authenticates separately via scoped Bearer tokens.
//!
//! Handler groups live in sibling submodules: `catalog` (mission/unit/
//! terrain listings and previews), `missions` (mission CRUD, ops,
//! validation, export), `lobbies` (lobby lifecycle REST), and `ws`
//! (WebSocket feeds). The `pub(crate)` mission-store helpers are
//! re-exported here for the MCP surface.

use crate::auth;
use crate::state::AppState;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use std::sync::Arc;

mod builtin;
mod catalog;
mod lobbies;
mod missions;
mod ws;

pub(crate) use missions::{
    mission_bundle_pub, mission_or_404, save_mission_to_disk_sync, store_id_of,
};
use catalog::*;
use lobbies::*;
use missions::*;
use ws::*;

type S = Arc<AppState>;

fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({"error": msg.into()}))).into_response()
}

/// Build the full application router.
pub fn build_router(state: S) -> Router {
    let public = Router::new()
        .route("/api/health", get(health))
        .route("/api/setup/status", get(setup_status))
        .route("/api/setup", post(setup))
        .route("/api/auth/login", post(login));

    // The retail archives are tens of MB — far over axum's 2 MB default
    // body limit, which otherwise drops the upload mid-flight and surfaces
    // in the SPA as a bare "Failed to fetch".
    let upload = Router::new()
        .route("/api/setup/assets/{name}", post(setup_assets))
        .layer(axum::extract::DefaultBodyLimit::max(512 * 1024 * 1024));

    let protected = Router::new()
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
        .route("/api/tokens", get(list_tokens).post(create_token))
        .route("/api/tokens/{id}", delete(revoke_token))
        .route("/api/audit", get(list_audit))
        .route("/api/catalog/missions", get(cat_missions))
        .route("/api/catalog/units", get(cat_units))
        .route("/api/catalog/terrains", get(cat_terrains))
        .route("/api/terrains/{stem}/map.png", get(terrain_map))
        .route("/api/units/{stem}/preview.png", get(unit_preview))
        .route("/api/icons/{name}", get(editor_icon))
        .route("/api/missions", get(list_missions).post(create_mission))
        .route(
            "/api/missions/{id}",
            get(get_mission).put(put_mission).delete(delete_mission),
        )
        .route("/api/missions/{id}/ops", post(mission_op))
        .route("/api/missions/{id}/undo", post(undo_mission))
        .route("/api/missions/{id}/save", post(save_mission))
        .route("/api/missions/{id}/validate", post(validate))
        .route("/api/missions/{id}/export.zip", get(export_zip))
        .route("/api/missions/{id}/export.pff", get(export_pff))
        .route("/api/lobbies", get(list_lobbies).post(create_lobby))
        .route("/api/lobbies/{id}", get(get_lobby).put(update_lobby).delete(delete_lobby))
        .route("/api/lobbies/{id}/start", post(start_lobby))
        .route("/api/lobbies/{id}/stop", post(stop_lobby))
        .route("/api/lobbies/{id}/restart", post(restart_lobby))
        .route("/api/lobbies/{id}/kick/{slot}", post(kick_player))
        .route("/api/lobbies/{id}/players", get(lobby_players))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/ws/lobbies", get(ws_lobbies))
        .route("/ws/editor/{id}", get(ws_editor))
        .layer(middleware::from_fn_with_state(state.clone(), session_guard));

    let mut app = Router::new()
        .merge(public)
        .merge(upload)
        .merge(protected)
        .route("/mcp", post(crate::mcp::http_handler))
        .with_state(state.clone());

    // Static SPA bundle (when present) with index fallback; otherwise a
    // built-in first-run setup/login page so visitors never hit a bare 404.
    let mut has_spa = false;
    if let Some(dir) = web_dir(&state) {
        let index = dir.join("index.html");
        if index.is_file() {
            let service = tower_http::services::ServeDir::new(&dir)
                .not_found_service(tower_http::services::ServeFile::new(index));
            app = app.fallback_service(service);
            has_spa = true;
        }
    }
    if !has_spa {
        app = app.fallback(builtin::page);
    }
    app
}

fn web_dir(state: &AppState) -> Option<std::path::PathBuf> {
    if let Some(configured) = &state.config.web_dir {
        return Some(configured.clone());
    }
    for candidate in [
        std::path::PathBuf::from("web/dist"),
        std::path::PathBuf::from("../web/dist"),
        std::path::PathBuf::from("server/web/dist"),
    ] {
        if candidate.join("index.html").is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Session guard for all protected routes. While setup is incomplete
/// (no admin password), protected routes answer 428 so the UI can route
/// to the wizard.
async fn session_guard(
    State(state): State<S>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    if !state.password_set() {
        return err(StatusCode::PRECONDITION_REQUIRED, "setup required");
    }
    match auth::session_cookie(req.headers()) {
        Some(tok) if state.sessions.valid(&tok) => next.run(req).await,
        _ => err(StatusCode::UNAUTHORIZED, "not authenticated"),
    }
}

// ---- health & setup ----------------------------------------------------

async fn health(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "mode": if state.password_set() { "ready" } else { "setup" },
        "assets": state.assets_ready(),
    }))
}

async fn setup_status(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "needs_password": !state.password_set(),
        "assets_present": state.assets_ready(),
        "asset_dir": state.asset_dir.lock().unwrap().clone(),
        "needs_setup": !state.password_set() || !state.assets_ready(),
    }))
}

#[derive(Deserialize)]
struct SetupBody {
    password: String,
}

async fn setup(State(state): State<S>, Json(body): Json<SetupBody>) -> Response {
    if state.password_set() {
        return err(StatusCode::CONFLICT, "admin password already set");
    }
    if body.password.len() < 8 {
        return err(StatusCode::BAD_REQUEST, "password must be at least 8 characters");
    }
    match auth::hash_password(&body.password) {
        Ok(password_hash) => match state.set_password(password_hash) {
            Ok(()) => {
                state.audit("admin", "admin", "setup", None, "admin password set".into());
                Json(serde_json::json!({"ok": true})).into_response()
            }
            Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
        },
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Upload one retail archive (`?name=cgold|resource` or the raw filename).
/// Validated through `cg_asset::Pff` before committing to disk.
async fn setup_assets(
    State(state): State<S>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
    body: axum::body::Bytes,
) -> Response {
    // Before setup this endpoint is open (part of first-run wizard); once
    // an admin password exists it requires a valid session like every
    // other protected route — archives are never anonymously writable.
    if state.password_set() {
        match auth::session_cookie(&headers) {
            Some(tok) if state.sessions.valid(&tok) => {}
            _ => return err(StatusCode::UNAUTHORIZED, "not authenticated"),
        }
    }
    let fname = match name.to_ascii_lowercase().as_str() {
        "cgold" | "cgold.pff" => "Cgold.pff",
        "resource" | "resource.pff" => "Resource.pff",
        _ => return err(StatusCode::BAD_REQUEST, "asset name must be cgold or resource"),
    };
    if body.len() < 16 {
        return err(StatusCode::BAD_REQUEST, "archive too small");
    }
    if cg_asset::Pff::open(std::io::Cursor::new(body.as_ref())).is_err() {
        return err(StatusCode::BAD_REQUEST, "not a valid PFF archive");
    }
    let dir = state.config.data_dir.join("assets");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    // WRITE-ONCE: `create_new` fails when the archive already exists, so
    // this endpoint — the only code anywhere that writes a file named
    // Cgold.pff/Resource.pff — can physically never overwrite a retail
    // archive. Deletes/replacements are a filesystem operation, not an API.
    let path = dir.join(fname);
    let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return err(
                StatusCode::CONFLICT,
                format!("{fname} already installed — retail archives are never overwritten"),
            );
        }
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    if let Err(e) = std::io::Write::write_all(&mut file, &body) {
        let _ = std::fs::remove_file(&path); // don't leave a truncated archive
        return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    state.refresh_assets();
    state.audit("admin", "admin", "setup_assets", None, format!("uploaded {fname}"));
    Json(serde_json::json!({"ok": true, "assets_present": state.assets_ready()})).into_response()
}

// ---- auth & tokens -----------------------------------------------------

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(State(state): State<S>, Json(body): Json<LoginBody>) -> Response {
    if !state.password_set() {
        return err(StatusCode::PRECONDITION_REQUIRED, "setup required");
    }
    if !state.check_password(&body.password) {
        return err(StatusCode::UNAUTHORIZED, "bad password");
    }
    let token = state.sessions.create();
    // Max-Age matches the server-side SESSION_TTL so the browser keeps the
    // credential for exactly the window the server will honor.
    let cookie = format!(
        "cg_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}",
        auth::SESSION_MAX_AGE_SECS
    );
    let mut resp = Json(serde_json::json!({"ok": true})).into_response();
    resp.headers_mut()
        .insert(header::SET_COOKIE, HeaderValue::from_str(&cookie).unwrap());
    resp
}

async fn logout(State(state): State<S>, headers: HeaderMap) -> Response {
    if let Some(tok) = auth::session_cookie(&headers) {
        state.sessions.revoke(&tok);
    }
    let mut resp = Json(serde_json::json!({"ok": true})).into_response();
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_static("cg_session=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0"),
    );
    resp
}

async fn me(State(_s): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({"ok": true, "role": "admin"}))
}

async fn list_tokens(State(state): State<S>) -> Json<serde_json::Value> {
    let tokens: Vec<serde_json::Value> = state
        .tokens()
        .iter()
        .map(|token| {
            serde_json::json!({
                "id": token.id, "label": token.label, "scopes": token.scopes,
                "created_unix": token.created_unix, "last_used_unix": token.last_used_unix,
            })
        })
        .collect();
    Json(serde_json::json!({"tokens": tokens}))
}

async fn list_audit(State(state): State<S>) -> Json<serde_json::Value> {
    let entries: Vec<serde_json::Value> = state
        .audit_entries()
        .iter()
        .map(|entry| {
            serde_json::json!({
                "unix": entry.unix, "actor": entry.actor, "identity": entry.identity,
                "action": entry.action, "subject": entry.subject, "detail": entry.detail,
            })
        })
        .collect();
    Json(serde_json::json!({"entries": entries}))
}

#[derive(Deserialize)]
struct NewToken {
    label: String,
    scopes: Vec<String>,
}

const VALID_SCOPES: [&str; 3] = ["editor:read", "editor:write", "lobby:admin"];

async fn create_token(State(state): State<S>, Json(body): Json<NewToken>) -> Response {
    if body.label.trim().is_empty() {
        return err(StatusCode::BAD_REQUEST, "label required");
    }
    for scope in &body.scopes {
        if !VALID_SCOPES.contains(&scope.as_str()) {
            return err(StatusCode::BAD_REQUEST, format!("unknown scope {scope:?}"));
        }
    }
    if body.scopes.is_empty() {
        return err(StatusCode::BAD_REQUEST, "at least one scope required");
    }
    let (plaintext, sha256) = auth::mint_bearer();
    match state.add_token(body.label, sha256, body.scopes) {
        Ok(record) => Json(serde_json::json!({"id": record.id, "token": plaintext})).into_response(),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn revoke_token(State(state): State<S>, AxumPath(token_id): AxumPath<u64>) -> Response {
    if state.revoke_token(token_id) {
        Json(serde_json::json!({"ok": true})).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "token not found")
    }
}

// ---- settings -----------------------------------------------------------

/// `GET /api/settings` — persisted server toggles and last-used lobby
/// creation defaults (server.json).
async fn get_settings(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "mcp_connection_log": state.mcp_connection_log(),
        "lobby_defaults": state.lobby_defaults(),
    }))
}

#[derive(Deserialize)]
struct SettingsBody {
    /// Persisted opt-in: log MCP client connect/disconnect events.
    #[serde(default)]
    mcp_connection_log: Option<bool>,
}

/// `PUT /api/settings` — partial update; omitted fields keep their value.
async fn put_settings(State(state): State<S>, Json(body): Json<SettingsBody>) -> Response {
    if let Some(on) = body.mcp_connection_log {
        if let Err(e) = state.set_mcp_connection_log(on) {
            return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
        state.audit(
            "admin",
            "admin",
            "settings",
            None,
            format!("mcp_connection_log={on}"),
        );
    }
    Json(serde_json::json!({
        "mcp_connection_log": state.mcp_connection_log(),
        "lobby_defaults": state.lobby_defaults(),
    }))
    .into_response()
}
