//! Axum REST + WebSocket surface (spec §4.4). Routes are split into a
//! public set (health/status/login) and a session-protected set; `/mcp`
//! authenticates separately via scoped Bearer tokens.
//!
//! Handler groups live in sibling submodules: `catalog` (mission/unit/
//! terrain listings and previews), `missions` (mission CRUD, ops,
//! validation, export), `lobbies` (lobby lifecycle REST), and `ws`
//! (WebSocket feeds). The `pub(crate)` mission-store helpers are
//! re-exported here for the MCP surface.

use crate::auth;
use crate::state::AppState;
use axum::extract::{ConnectInfo, Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use futures_util::StreamExt;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

mod builtin;
mod catalog;
mod lobbies;
mod missions;
mod ws;

pub(crate) use missions::{
    mission_document_and_bundle_pub, mission_or_404, save_mission_to_disk_sync, store_id_of,
};
use catalog::*;
use lobbies::*;
use missions::*;
use ws::*;

type S = Arc<AppState>;

/// Retail archives are roughly 57 MiB and 145 MiB. Uploads stream to disk,
/// but this ceiling also stops unbounded multipart-less bodies before they
/// consume storage.
const MAX_ARCHIVE_UPLOAD_BYTES: usize = 256 * 1024 * 1024;

fn session_cookie_value(token: &str, max_age_secs: u64, secure: bool) -> String {
    let secure_flag = if secure { "; Secure" } else { "" };
    format!("cg_session={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age_secs}{secure_flag}")
}

fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(serde_json::json!({"error": msg.into()}))).into_response()
}

/// Build the full application router.
pub fn build_router(state: S) -> Router {
    let public = Router::new()
        .route("/api/health", get(health))
        .route("/api/setup/status", get(setup_status))
        .route("/api/auth/login", post(login));

    // The retail archives are tens of MB — far over axum's 2 MB default
    // body limit, which otherwise drops the upload mid-flight and surfaces
    // in the SPA as a bare "Failed to fetch".
    let upload = Router::new()
        .route("/api/setup/assets/{name}", post(setup_assets))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_ARCHIVE_UPLOAD_BYTES));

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
        .route("/api/map-glyphs/{code}", get(map_glyph))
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

    // Browser game client: the wasm bundle is plain static content nested
    // at /play. It deliberately bypasses the SPA fallback - a missing
    // bundle means no route at all rather than a confusing admin-page
    // render, and the client never falls back to index.html for unknown
    // paths because it owns no client-side routes.
    if let Some(dir) = play_dir(&state) {
        if dir.join("index.html").is_file() {
            let service = tower_http::services::ServeDir::new(&dir);
            app = app.nest_service("/play", service);
        }
    }

    // Static SPA bundle (when present) with index fallback; otherwise a
    // built-in login/asset-setup page so visitors never hit a bare 404.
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
    app.layer(middleware::from_fn_with_state(state, web_security))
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

fn play_dir(state: &AppState) -> Option<std::path::PathBuf> {
    if let Some(configured) = &state.config.play_dir {
        return Some(configured.clone());
    }
    for candidate in [
        std::path::PathBuf::from("build/play"),
        std::path::PathBuf::from("../build/play"),
        std::path::PathBuf::from("server/build/play"),
    ] {
        if candidate.join("index.html").is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Session guard for all protected routes. When no environment-supplied
/// admin credential exists, authentication is disabled and the routes are
/// intentionally open; otherwise a valid admin session is required.
async fn session_guard(
    State(state): State<S>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    if !state.password_set() {
        return next.run(req).await;
    }
    match auth::session_cookie(req.headers()) {
        Some(tok) if state.sessions.valid(&tok) => next.run(req).await,
        _ => err(StatusCode::UNAUTHORIZED, "not authenticated"),
    }
}

/// Browser hardening applied to API and static responses. Same-origin
/// Origin checks are deliberately semantic rather than token-based: the
/// session cookie is already SameSite=Strict, and this catches the remaining
/// legacy-browser/WebSocket cases without changing the admin API contract.
async fn web_security(
    State(state): State<S>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method_is_mutation = matches!(
        req.method(),
        &axum::http::Method::POST | &axum::http::Method::PUT | &axum::http::Method::PATCH | &axum::http::Method::DELETE
    );
    let websocket_upgrade = req
        .headers()
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    if (method_is_mutation || websocket_upgrade) && !same_origin_request(req.headers()) {
        return err(StatusCode::FORBIDDEN, "cross-origin browser request rejected");
    }

    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.entry("x-content-type-options").or_insert(HeaderValue::from_static("nosniff"));
    headers.entry("referrer-policy").or_insert(HeaderValue::from_static("no-referrer"));
    // The game client is embedded by the admin SPA in a same-origin iframe,
    // so /play responses must permit same-origin framing; everything else
    // stays unframable.
    let is_play = path.starts_with("/play");
    headers.entry("x-frame-options").or_insert(HeaderValue::from_static(
        if is_play { "SAMEORIGIN" } else { "DENY" },
    ));
    // The game client's CSP adds wasm-unsafe-eval to script-src: WebAssembly
    // compilation is blocked as script evaluation without it. The exception
    // is scoped to the /play bundle only - the admin SPA and API keep the
    // stricter policy. The only other differing directive is frame-ancestors
    // ('self' vs 'none') for the iframe embed; the wasm module, its JS
    // glue, and the page are all same-origin static files, and the client
    // opens no connections of its own in the single-player build.
    let csp = if is_play {
        "default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'self'; form-action 'self'; img-src 'self' data: blob:; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; connect-src 'self' ws: wss:"
    } else {
        "default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'self'; img-src 'self' data: blob:; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self' ws: wss:"
    };
    headers
        .entry("content-security-policy")
        .or_insert(HeaderValue::from_static(csp));
    if state.config.secure_cookies {
        headers.entry("strict-transport-security").or_insert(HeaderValue::from_static(
            "max-age=31536000; includeSubDomains",
        ));
    }
    if path.starts_with("/api/") || path.starts_with("/ws/") || path == "/mcp" {
        headers.entry(header::CACHE_CONTROL).or_insert(HeaderValue::from_static("no-store"));
    }
    response
}

fn same_origin_request(headers: &HeaderMap) -> bool {
    // Native clients normally omit Origin. Browser fetch/WebSocket requests
    // include it for the cases we guard, and `null` is not trusted.
    let Some(origin) = headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()) else {
        return true;
    };
    let Some(host) = headers.get(header::HOST).and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let Ok(origin_uri) = origin.parse::<axum::http::Uri>() else {
        return false;
    };
    origin_uri
        .authority()
        .is_some_and(|authority| authority.as_str().eq_ignore_ascii_case(host))
}

// ---- health & setup ----------------------------------------------------

async fn health(State(state): State<S>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "ok": true,
        "mode": if state.assets_ready() { "ready" } else { "setup" },
        "assets": state.assets_ready(),
    }))
}

async fn setup_status(State(state): State<S>, headers: HeaderMap) -> Json<serde_json::Value> {
    // This endpoint is reachable before authentication so the login/asset
    // gate can render, so do not disclose host filesystem layout there. The
    // path remains available to an authenticated administrator for settings
    // and diagnostics.
    let authenticated = !state.password_set()
        || auth::session_cookie(&headers)
            .map(|token| state.sessions.valid(&token))
            .unwrap_or(false);
    let asset_dir = if authenticated {
        state.asset_dir.lock().unwrap().clone()
    } else {
        None
    };
    Json(serde_json::json!({
        "auth_required": state.password_set(),
        "assets_present": state.assets_ready(),
        "asset_dir": asset_dir,
        "needs_setup": !state.assets_ready(),
    }))
}

/// Upload one retail archive (`?name=cgold|resource` or the raw filename).
/// The body streams to a private temporary file and is validated through
/// `cg_asset::Pff` before it is atomically linked into the write-once asset
/// name; archives are never fully buffered in memory.
async fn setup_assets(
    State(state): State<S>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
    body: axum::body::Body,
) -> Response {
    // Archive writes follow the same optional authentication policy as the
    // rest of the admin plane: when a credential is configured they require
    // an admin session; when authentication is disabled they are open.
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
    let dir = state.config.data_dir.join("assets");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    let final_path = dir.join(fname);
    if final_path.exists() {
        return err(
            StatusCode::CONFLICT,
            format!("{fname} already installed — retail archives are never overwritten"),
        );
    }

    let temp_path = dir.join(format!(".cg-upload-{}.tmp", crate::security::rand_hex(8)));
    let mut file = match tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .await
    {
        Ok(file) => file,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let mut body_stream = body.into_data_stream();
    let mut written = 0usize;
    let mut upload_error = None;
    while let Some(chunk) = body_stream.next().await {
        match chunk {
            Ok(bytes) => {
                written = written.saturating_add(bytes.len());
                if written > MAX_ARCHIVE_UPLOAD_BYTES {
                    upload_error = Some((StatusCode::PAYLOAD_TOO_LARGE, "archive upload too large".to_string()));
                    break;
                }
                if let Err(e) = file.write_all(&bytes).await {
                    upload_error = Some((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
                    break;
                }
            }
            Err(e) => {
                upload_error = Some((StatusCode::BAD_REQUEST, format!("upload body error: {e}")));
                break;
            }
        }
    }
    if upload_error.is_none() {
        if let Err(e) = file.flush().await {
            upload_error = Some((StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
        }
    }
    drop(file);
    if let Some((status, message)) = upload_error {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return err(status, message);
    }
    if written < 16 {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return err(StatusCode::BAD_REQUEST, "archive too small");
    }

    let validation_path = temp_path.clone();
    let valid_archive = tokio::task::spawn_blocking(move || {
        std::fs::File::open(&validation_path)
            .ok()
            .and_then(|file| cg_asset::Pff::open(file).ok())
            .is_some_and(|archive| !archive.entries().is_empty())
    })
    .await
    .unwrap_or(false);
    if !valid_archive {
        let _ = tokio::fs::remove_file(&temp_path).await;
        return err(StatusCode::BAD_REQUEST, "not a valid PFF archive");
    }

    // WRITE-ONCE: creating a hard link fails when the final archive exists,
    // including races with a concurrent upload. The temporary name is then
    // unlinked, leaving only the canonical read-only asset path.
    match std::fs::hard_link(&temp_path, &final_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return err(
                StatusCode::CONFLICT,
                format!("{fname} already installed — retail archives are never overwritten"),
            );
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&temp_path).await;
            return err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }
    // A stale temporary hard-link name is harmless if unlink fails; startup
    // cleanup removes the namespaced `.cg-upload-*.tmp` fragment later.
    let _ = tokio::fs::remove_file(&temp_path).await;
    state.refresh_assets();
    state.audit_with_metadata(
        "admin",
        "admin",
        "setup_assets",
        None,
        None,
        Some(peer),
        format!("uploaded {fname} ({written} bytes)"),
    );
    Json(serde_json::json!({"ok": true, "assets_present": state.assets_ready()})).into_response()
}

// ---- auth & tokens -----------------------------------------------------

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(
    State(state): State<S>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(body): Json<LoginBody>,
) -> Response {
    if !state.password_set() {
        return Json(serde_json::json!({"ok": true, "auth_required": false})).into_response();
    }
    if let Err(retry_after) = state.login_throttle.check(peer.ip()) {
        let mut response = err(
            StatusCode::TOO_MANY_REQUESTS,
            format!("too many failed logins; retry in {retry_after} seconds"),
        );
        if let Ok(value) = HeaderValue::from_str(&retry_after.to_string()) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }
    let password_hash = state
        .admin_password_hash()
        .expect("password_set implies a runtime admin password hash");
    let permit = state
        .password_verify_permits
        .acquire()
        .await
        .expect("password verification semaphore is never closed");
    let password = body.password;
    let valid = tokio::task::spawn_blocking(move || auth::verify_password(&password, &password_hash))
        .await
        .unwrap_or(false);
    drop(permit);
    if !valid {
        state.login_throttle.record_failure(peer.ip());
        state.audit_with_metadata(
            "admin",
            "admin",
            "login",
            None,
            None,
            Some(peer),
            "admin login failed".into(),
        );
        return err(StatusCode::UNAUTHORIZED, "bad password");
    }
    state.login_throttle.record_success(peer.ip());
    state.audit_with_metadata(
        "admin",
        "admin",
        "login",
        None,
        None,
        Some(peer),
        "admin login succeeded".into(),
    );
    let token = state.sessions.create();
    // Max-Age matches the server-side SESSION_TTL so the browser keeps the
    // credential for exactly the window the server will honor.
    let cookie = session_cookie_value(&token, auth::SESSION_MAX_AGE_SECS, state.config.secure_cookies);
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
    let cookie = session_cookie_value("", 0, state.config.secure_cookies);
    resp.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&cookie).expect("session cookie attributes are valid header text"),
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
                "action": entry.action, "subject": entry.subject, "scope": entry.scope,
                "remote_addr": entry.remote_addr, "detail": entry.detail,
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

async fn create_token(
    State(state): State<S>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(body): Json<NewToken>,
) -> Response {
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
        Ok(record) => {
            state.audit_with_metadata(
                "admin",
                "admin",
                "token_create",
                Some(record.id.to_string()),
                None,
                Some(peer),
                format!("label={:?} scopes={}", record.label, record.scopes.join(",")),
            );
            Json(serde_json::json!({"id": record.id, "token": plaintext})).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn revoke_token(
    State(state): State<S>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    AxumPath(token_id): AxumPath<u64>,
) -> Response {
    if state.revoke_token(token_id) {
        state.audit_with_metadata(
            "admin",
            "admin",
            "token_revoke",
            Some(token_id.to_string()),
            None,
            Some(peer),
            String::new(),
        );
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
