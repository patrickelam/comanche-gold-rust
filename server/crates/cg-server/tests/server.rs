//! Server integration tests: environment-configured login + cookie auth,
//! scoped Bearer MCP enforcement, MCP create→place→validate→save end-to-end,
//! lobby lifecycle, mission synchronization, and state-sync capability gates.

use cg_server::missions::{MissionStore, StoreId};
use cg_server::proto::{self, Frame, JoinRequest, ty};
use cg_server::{AppState, LobbyManager, ServerConfig, build_router, serve_game};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::future::IntoFuture;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn temp_data_dir(tag: &str) -> PathBuf {
    let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("cgserver-test-{tag}-{}-{counter}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_state_with_secure_cookies(tag: &str, secure_cookies: bool) -> Arc<AppState> {
    let mut state = AppState::init(ServerConfig {
        assets_dir: None,
        data_dir: temp_data_dir(tag),
        admin_bind: "127.0.0.1:0".parse().unwrap(),
        game_bind: "127.0.0.1:0".parse().unwrap(),
        web_dir: None,
        play_dir: None,
        secure_cookies,
    });
    let lobbies = test_lobby_manager();
    if let Some(dir) = state.asset_dir.lock().unwrap().clone() {
        lobbies.set_asset_dir(dir);
    }
    Arc::get_mut(&mut state).expect("fresh test state is unique").lobbies = lobbies;
    install_test_admin_password(&state);
    state
}

fn test_state(tag: &str) -> Arc<AppState> {
    test_state_with_secure_cookies(tag, false)
}

fn install_test_admin_password(state: &AppState) {
    static TEST_ADMIN_HASH: OnceLock<String> = OnceLock::new();
    let hash = TEST_ADMIN_HASH
        .get_or_init(|| cg_server::auth::hash_password("s3cret-password").unwrap());
    state.set_runtime_admin_password_hash(hash.clone());
}

/// Spawn the axum app on an ephemeral port; returns the base URL.
async fn spawn_http(state: Arc<AppState>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(
        axum::serve(
            listener,
            build_router(state).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .into_future(),
    );
    format!("127.0.0.1:{port}")
}

/// Spawn the game listener on an ephemeral port; returns host:port.
async fn spawn_game(mgr: Arc<LobbyManager>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(serve_game(listener, mgr));
    format!("127.0.0.1:{port}")
}

/// Lobby protocol tests do not depend on the copyrighted retail terrain
/// archives. Their epochs exercise the real construction path, but asset-less
/// runs cannot become live simulations. Suppressing the resulting construction
/// failure event keeps the lobby lifecycle deterministic so these tests cover
/// the protocol/state machine rather than scheduler timing.
fn test_lobby_manager() -> Arc<LobbyManager> {
    LobbyManager::new_with_epoch_spawner(Arc::new(|config| {
        let (epoch, mut events) = cg_server::game_epoch::spawn(config);
        let (tx, rx) = tokio::sync::mpsc::channel(128);
        tokio::spawn(async move {
            while let Some(event) = events.recv().await {
                if matches!(event, cg_server::game_epoch::GameEpochEvent::Failed(_)) {
                    continue;
                }
                if tx.send(event).await.is_err() {
                    break;
                }
            }
        });
        (epoch, rx)
    }))
}

/// Minimal blocking HTTP/1.1 client for tests.
struct Http {
    host: String,
    cookie: Option<String>,
}

struct HttpResp {
    status: u16,
    head: String,
    body: String,
    set_cookie: Option<String>,
}

/// Whether the buffered response already contains the complete head and
/// content-length-delimited body. The loopback server can close the socket
/// with a reset after the final byte on some platforms; a complete response
/// remains valid even when the close is not a graceful EOF.
fn complete_http_response(bytes: &[u8]) -> bool {
    let Some(head_end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&bytes[..head_end]);
    let Some(content_length) = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.trim().eq_ignore_ascii_case("content-length"))
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
    else {
        return false;
    };
    bytes.len() >= head_end + 4 + content_length
}

impl Http {
    fn new(host: &str) -> Http {
        Http { host: host.to_string(), cookie: None }
    }

    fn request(&mut self, method: &str, path: &str, body: Option<(String, Vec<u8>)>, bearer: Option<&str>) -> HttpResp {
        self.request_with_headers(method, path, body, bearer, &[])
    }

    fn request_with_headers(
        &mut self,
        method: &str,
        path: &str,
        body: Option<(String, Vec<u8>)>,
        bearer: Option<&str>,
        extra_headers: &[(&str, &str)],
    ) -> HttpResp {
        let mut stream = TcpStream::connect(&self.host).unwrap();
        stream.set_read_timeout(Some(std::time::Duration::from_secs(15))).unwrap();
        let mut request_head = format!("{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n", self.host);
        if let Some(cookie) = &self.cookie {
            request_head += &format!("Cookie: cg_session={cookie}\r\n");
        }
        if let Some(token) = bearer {
            request_head += &format!("Authorization: Bearer {token}\r\n");
        }
        for (name, value) in extra_headers {
            request_head += &format!("{name}: {value}\r\n");
        }
        let body_bytes = body.as_ref().map(|(_, bytes)| bytes.clone()).unwrap_or_default();
        if let Some((content_type, _)) = &body {
            request_head += &format!("Content-Type: {content_type}\r\n");
        }
        request_head += &format!("Content-Length: {}\r\n\r\n", body_bytes.len());
        stream.write_all(request_head.as_bytes()).unwrap();
        stream.write_all(&body_bytes).unwrap();
        let mut response_bytes = Vec::new();
        let mut read_buf = [0u8; 8192];
        loop {
            match stream.read(&mut read_buf) {
                Ok(0) => break,
                Ok(count) => {
                    response_bytes.extend_from_slice(&read_buf[..count]);
                    if complete_http_response(&response_bytes) {
                        break;
                    }
                }
                Err(_) if complete_http_response(&response_bytes) => break,
                Err(error) => panic!("{method} {path} response read failed: {error}"),
            }
        }
        let text = String::from_utf8_lossy(&response_bytes).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|status_text| status_text.parse().ok())
            .unwrap_or(0);
        let set_cookie = head
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("set-cookie:"))
            .and_then(|line| line.split_once('='))
            .map(|(_, cookie_value)| cookie_value.split(';').next().unwrap_or("").trim().to_string());
        HttpResp { status, head: head.to_string(), body: body.to_string(), set_cookie }
    }

    fn get(&mut self, path: &str) -> HttpResp {
        self.request("GET", path, None, None)
    }

    fn post_json(&mut self, path: &str, payload: &Value) -> HttpResp {
        self.request("POST", path, Some(("application/json".into(), payload.to_string().into_bytes())), None)
    }

    fn post_empty(&mut self, path: &str) -> HttpResp {
        self.request("POST", path, None, None)
    }

    fn put_json(&mut self, path: &str, payload: &Value) -> HttpResp {
        self.request("PUT", path, Some(("application/json".into(), payload.to_string().into_bytes())), None)
    }

    fn mcp(&mut self, token: &str, request_payload: &Value) -> Value {
        let response = self.request(
            "POST",
            "/mcp",
            Some(("application/json".into(), request_payload.to_string().into_bytes())),
            Some(token),
        );
        assert!(response.status == 200, "mcp status {} body {}", response.status, response.body);
        serde_json::from_str(&response.body).unwrap_or(json!({}))
    }
}

fn rpc(request_id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
}

fn rpc_tool(request_id: u64, name: &str, args: Value) -> Value {
    rpc(request_id, "tools/call", json!({"name": name, "arguments": args}))
}

fn tool_json(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"].as_str().unwrap_or("{}");
    serde_json::from_str(text).unwrap_or(json!({"raw": text}))
}

async fn admin_http(state: Arc<AppState>) -> (String, Http) {
    install_test_admin_password(&state);
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    assert_eq!(response.status, 200, "{}", response.body);
    http.cookie = response.set_cookie;
    (host, http)
}

fn create_custom_mission(http: &mut Http, stem: &str, title: &str) -> String {
    let response = http.post_json("/api/missions", &json!({"stem": stem, "title": title}));
    assert_eq!(response.status, 200, "{}", response.body);
    serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_str().unwrap().to_string()
}

fn set_custom_mission_type(http: &mut Http, mission_id: &str, mission_type: i32) {
    let response = http.post_json(
        &format!("/api/missions/{mission_id}/ops"),
        &json!({"op": "set_mission_meta", "mission_type": mission_type}),
    );
    assert_eq!(response.status, 200, "{}", response.body);
}

fn create_http_lobby(http: &mut Http, name: &str, mission_ref: &str, min_players: u8) -> u32 {
    let response = http.post_json("/api/lobbies", &json!({
        "name": name,
        "mode": "coop",
        "min_players": min_players,
        "max_players": 4,
        "mission": mission_ref,
        "sync_mode": "modern",
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap() as u32
}

// ---- HTTP / auth / MCP -------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn environment_login_and_cookie_auth() {
    let state = test_state("auth");
    *state.asset_dir.lock().unwrap() = Some(PathBuf::from("/private-assets"));
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);

    // Health is public; protected routes demand a session. Public setup
    // status does not disclose the host asset path.
    assert_eq!(http.get("/api/health").status, 200);
    assert_eq!(http.get("/api/missions").status, 401);
    let status: Value = serde_json::from_str(&http.get("/api/setup/status").body).unwrap();
    assert!(status["asset_dir"].is_null(), "{status}");
    assert_eq!(status["auth_required"], true, "{status}");

    // Interactive password claiming is not an API surface.
    let setup_status = http.post_json("/api/setup", &json!({"password": "another-pass"})).status;
    assert!(matches!(setup_status, 404 | 405), "setup status {setup_status}");
    let upload_status = http
        .request(
            "POST",
            "/api/setup/assets/cgold",
            Some(("application/octet-stream".into(), Vec::<u8>::new())),
            None,
        )
        .status;
    assert_eq!(upload_status, 401);
    assert_eq!(http.get("/api/missions").status, 401);

    // Bad password rejected; good password returns the session cookie.
    assert_eq!(http.post_json("/api/auth/login", &json!({"password": "wrong-password"})).status, 401);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    assert_eq!(response.status, 200);
    http.cookie = response.set_cookie;
    assert!(http.cookie.as_deref().unwrap().len() > 32);

    assert_eq!(http.get("/api/auth/me").status, 200);
    assert_eq!(http.get("/api/missions").status, 200);
    let status: Value = serde_json::from_str(&http.get("/api/setup/status").body).unwrap();
    assert_eq!(status["asset_dir"], "/private-assets", "{status}");

    // Security audit entries carry peer metadata for network-originated auth actions.
    let audit: Value = serde_json::from_str(&http.get("/api/audit").body).unwrap();
    assert!(
        audit["entries"].as_array().unwrap().iter().any(|entry| {
            entry["action"] == "login"
                && entry["detail"] == "admin login failed"
                && entry["remote_addr"].as_str().unwrap_or("").starts_with("127.0.0.1:")
        }),
        "{audit}"
    );
    assert!(
        audit["entries"].as_array().unwrap().iter().any(|entry| {
            entry["action"] == "login"
                && entry["detail"] == "admin login succeeded"
                && entry["remote_addr"].as_str().unwrap_or("").starts_with("127.0.0.1:")
        }),
        "{audit}"
    );

    // Logout invalidates.
    assert_eq!(http.request("POST", "/api/auth/logout", None, None).status, 200);
    assert_eq!(http.get("/api/missions").status, 401);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_persisted_admin_hash_is_ignored() {
    let data_dir = temp_data_dir("legacy-admin-hash");
    let legacy_hash = cg_server::auth::hash_password("s3cret-password").unwrap();
    std::fs::write(
        cg_server::ServerData::path(&data_dir),
        format!(r#"{{"admin_password_hash":"{legacy_hash}","tokens":[]}}"#),
    )
    .unwrap();
    let state = AppState::init(ServerConfig {
        assets_dir: None,
        data_dir: data_dir.clone(),
        admin_bind: "127.0.0.1:0".parse().unwrap(),
        game_bind: "127.0.0.1:0".parse().unwrap(),
        web_dir: None,
        play_dir: None,
        secure_cookies: false,
    });
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);

    let status: Value = serde_json::from_str(&http.get("/api/setup/status").body).unwrap();
    assert_eq!(status["auth_required"], false, "{status}");

    // With no environment credential installed, the legacy disk hash neither
    // authenticates nor gates the admin plane: startup is intentionally in
    // unauthenticated mode.
    assert_eq!(http.get("/api/missions").status, 200);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    assert_eq!(response.status, 200, "{}", response.body);
    let login: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(login["auth_required"], false, "{login}");

    let archive = cg_mission_edit::pff_write::build_pff(&[("HELLO.TXT", b"hi")]).unwrap();
    let response = http.request(
        "POST",
        "/api/setup/assets/cgold",
        Some(("application/octet-stream".into(), archive)),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);

    let scrubbed = std::fs::read_to_string(cg_server::ServerData::path(&data_dir)).unwrap();
    assert!(!scrubbed.contains("admin_password_hash"), "{scrubbed}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browser_security_headers_and_origin_guard() {
    let state = test_state("web-security");
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);

    let response = http.get("/api/health");
    assert_eq!(response.status, 200);
    let head = response.head.to_ascii_lowercase();
    assert!(head.contains("x-content-type-options: nosniff"), "{head}");
    assert!(head.contains("referrer-policy: no-referrer"), "{head}");
    assert!(head.contains("x-frame-options: deny"), "{head}");
    assert!(head.contains("content-security-policy:"), "{head}");
    assert!(head.contains("cache-control: no-store"), "{head}");

    let body = Some(("application/json".to_string(), json!({"password": "s3cret-password"}).to_string().into_bytes()));
    let hostile = http.request_with_headers(
        "POST",
        "/api/auth/login",
        body.clone(),
        None,
        &[("Origin", "https://attacker.example")],
    );
    assert_eq!(hostile.status, 403, "{}", hostile.body);
    let same_origin = http.request_with_headers(
        "POST",
        "/api/auth/login",
        body,
        None,
        &[("Origin", &format!("http://{host}"))],
    );
    assert_eq!(same_origin.status, 200, "{}", same_origin.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secure_cookie_mode_marks_cookies_and_sends_hsts() {
    let state = test_state_with_secure_cookies("secure-cookies", true);
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    assert_eq!(response.status, 200, "{}", response.body);
    let head = response.head.to_ascii_lowercase();
    assert!(head.contains("cg_session="), "{head}");
    assert!(head.contains("; secure"), "{head}");
    assert!(head.contains("strict-transport-security: max-age=31536000"), "{head}");
}

/// RETAIL WRITE PROTECTION contract: it must be impossible — at the type
/// level and at every endpoint — for any request to overwrite a retail
/// archive or a retail mission. Custom missions live exclusively in the
/// slug-keyed `MissionStore` under `<data>/missions/`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retail_missions_are_write_proof() {
    let state = test_state("retailproof");
    let data_dir = state.config.data_dir.clone();
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;

    // 1. `StoreId` — the ONLY type that can name a writable mission —
    //    rejects retail refs, path separators, dots, uppercase, empty.
    for bad in ["retail:c1m1", "custom:x:y", "../escape", "a/b", "C1M1", "", "x.y"] {
        assert!(StoreId::new(bad).is_none(), "StoreId accepted {bad:?}");
    }
    assert!(StoreId::new("cust01-2_x").is_some());

    // 2. Archive upload is write-once: a second POST for the same archive
    //    is 409 and the bytes on disk are untouched.
    let pff = cg_mission_edit::pff_write::build_pff(&[("HELLO.TXT", b"hi")]).unwrap();
    let response = http.request(
        "POST",
        "/api/setup/assets/cgold",
        Some(("application/octet-stream".into(), pff.clone())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let archive = data_dir.join("assets").join("Cgold.pff");
    assert_eq!(std::fs::read(&archive).unwrap(), pff);
    let tampered = cg_mission_edit::pff_write::build_pff(&[("HELLO.TXT", b"EVIL")]).unwrap();
    let response = http.request(
        "POST",
        "/api/setup/assets/cgold",
        Some(("application/octet-stream".into(), tampered)),
        None,
    );
    assert_eq!(response.status, 409, "{}", response.body);
    assert_eq!(
        std::fs::read(&archive).unwrap(),
        pff,
        "the installed archive must be byte-identical after a rejected re-upload"
    );

    // 3. PUT on `retail:` is a Save-As fork returning a new slug-safe id —
    //    never a write to a retail-named path.
    let response = http.post_json("/api/missions", &json!({"stem": "T001", "title": "t"}));
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_str().unwrap().to_string();
    let doc = http.get(&format!("/api/missions/{mission_id}")).body;
    let response = http.request(
        "PUT",
        "/api/missions/retail:C1M1",
        Some(("application/json".into(), doc.into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let new_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_str().unwrap().to_string();
    assert!(StoreId::new(&new_id).is_some(), "fork id {new_id:?} not slug-safe");
    assert_ne!(new_id, "retail:c1m1");

    // 4. DELETE on `retail:` is forbidden outright.
    assert_eq!(http.request("DELETE", "/api/missions/retail:C1M1", None, None).status, 403);

    // 5. An op on `retail:` cannot reach any writable retail state either.
    //    Mount both archives (Resource.pff too) so the vault is live; the
    //    retail lookup then fails with 404 — never touching
    //    `data/missions/retail:*`.
    let res_pff = cg_mission_edit::pff_write::build_pff(&[("RES.TXT", b"R")]).unwrap();
    let response = http.request(
        "POST",
        "/api/setup/assets/resource",
        Some(("application/octet-stream".into(), res_pff)),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let response = http.post_json(
        "/api/missions/retail:C1M1/ops",
        &json!({"op": "set_briefing_text", "loading_text": ["x"]}),
    );
    assert_eq!(response.status, 404, "{}", response.body);

    // 6. MCP save on a retail ref is refused.
    let response = http.post_json("/api/tokens", &json!({"label": "w", "scopes": ["editor:write"]}));
    let wtok = serde_json::from_str::<Value>(&response.body).unwrap()["token"].as_str().unwrap().to_string();
    let response = http.mcp(&wtok, &rpc_tool(7, "save_mission", json!({"mission_id": "retail:C1M1"})));
    let response_text = response.to_string();
    assert!(response_text.contains("read-only") || response_text.contains("error"), "{response_text}");

    // 7. Every directory in the mission store is a valid StoreId — nothing
    //    colon-named (or worse) can exist under <data>/missions/.
    let dirs: Vec<String> = std::fs::read_dir(data_dir.join("missions"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .collect();
    assert!(
        dirs.iter().all(|dir_name| StoreId::new(dir_name).is_some()),
        "non-slug store dir(s): {dirs:?}"
    );
    assert!(dirs.contains(&new_id));
}

#[test]
fn mission_store_enforces_count_and_document_bounds() {
    let dir = temp_data_dir("mission-store-limits");
    let mut store = MissionStore::load(&dir).unwrap();
    let blank = || cg_mission_edit::MissionDocument {
        stem: "TEST01".into(),
        ..Default::default()
    };
    for _ in 0..256 {
        store.insert(blank()).expect("mission within count quota");
    }
    let count_error = store.insert(blank()).expect_err("mission count quota");
    assert!(count_error.to_string().contains("count limit"), "{count_error}");

    let mut exploding = blank();
    exploding.trailing_separators = 1_000_000;
    let bounds_error = store.insert(exploding).expect_err("separator expansion rejected");
    assert!(bounds_error.to_string().contains("trailing separators"), "{bounds_error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_bearer_scope_enforcement() {
    let state = test_state("scopes");
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);

    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;

    // No bearer → 401; garbage bearer → 401.
    assert_eq!(http.request("POST", "/mcp", Some(("application/json".into(), b"{}".to_vec())), None).status, 401);
    assert_eq!(http.request("POST", "/mcp", Some(("application/json".into(), b"{}".to_vec())), Some("cg_mcp_bogus")).status, 401);

    // Read-scoped token.
    let response = http.post_json("/api/tokens", &json!({"label": "reader", "scopes": ["editor:read"]}));
    assert_eq!(response.status, 200, "{}", response.body);
    let read_tok: String = serde_json::from_str::<Value>(&response.body).unwrap()["token"].as_str().unwrap().to_string();
    assert!(read_tok.starts_with("cg_mcp_"));

    // tools/list only advertises read-scoped tools.
    let list_response = http.mcp(&read_tok, &rpc(1, "tools/list", json!({})));
    let names: Vec<String> = list_response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"list_missions".to_string()));
    assert!(!names.contains(&"create_mission".to_string()));

    // Read token may read but not write.
    let ok = http.mcp(&read_tok, &rpc_tool(2, "list_missions", json!({})));
    assert!(ok["result"].is_object(), "{ok}");
    let denied = http.mcp(&read_tok, &rpc_tool(3, "create_mission", json!({"stem": "T001"})));
    assert_eq!(denied["error"]["code"], -32001, "{denied}");

    // lobby:admin scope is opt-in: a writer still can't create lobbies.
    let response = http.post_json("/api/tokens", &json!({"label": "writer", "scopes": ["editor:write"]}));
    let write_tok: String = serde_json::from_str::<Value>(&response.body).unwrap()["token"].as_str().unwrap().to_string();
    let denied = http.mcp(&write_tok, &rpc_tool(4, "create_lobby", json!({"mission": "custom:x"})));
    assert_eq!(denied["error"]["code"], -32001, "{denied}");

    // Token revocation kills access.
    let token_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap();
    assert_eq!(http.request("DELETE", &format!("/api/tokens/{token_id}"), None, None).status, 200);
    let denied = http.request(
        "POST",
        "/mcp",
        Some(("application/json".into(), rpc_tool(5, "list_lobbies", json!({})).to_string().into_bytes())),
        Some(&write_tok),
    );
    assert_eq!(denied.status, 401);

    let audit: Value = serde_json::from_str(&http.get("/api/audit").body).unwrap();
    assert!(
        audit["entries"].as_array().unwrap().iter().any(|entry| {
            entry["action"] == "token_create"
                && entry["subject"] == token_id.to_string()
                && entry["detail"].as_str().unwrap_or("").contains("writer")
                && entry["remote_addr"].as_str().unwrap_or("").starts_with("127.0.0.1:")
        }),
        "{audit}"
    );
    assert!(
        audit["entries"].as_array().unwrap().iter().any(|entry| {
            entry["action"] == "token_revoke"
                && entry["subject"] == token_id.to_string()
                && entry["remote_addr"].as_str().unwrap_or("").starts_with("127.0.0.1:")
        }),
        "{audit}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mcp_create_place_validate_save_e2e() {
    let state = test_state("mcpe2e");
    let host = spawn_http(state.clone()).await;
    let mut http = Http::new(&host);

    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;
    let response = http.post_json("/api/tokens", &json!({"label": "bot", "scopes": ["editor:read", "editor:write"]}));
    let token: String = serde_json::from_str::<Value>(&response.body).unwrap()["token"].as_str().unwrap().to_string();

    // create_mission (blank — no retail assets needed)
    let response = http.mcp(&token, &rpc_tool(1, "create_mission", json!({"stem": "TST01", "title": "Gate Test"})));
    let mission_id = tool_json(&response)["id"].as_str().unwrap().to_string();

    // place_unit resolves a unit stem into the ai_types table.
    let response = http.mcp(&token, &rpc_tool(2, "place_unit", json!({
        "mission_id": mission_id, "unit": "PLAYER", "x": 100 << 19, "z": 200 << 19, "unit_group": 2
    })));
    let diff = tool_json(&response)["diff"].clone();
    assert_eq!(diff["op"], "place_unit", "{diff}");
    let placement_id = diff["placement_ids"][0].as_u64().unwrap();

    // move_unit
    let response = http.mcp(&token, &rpc_tool(3, "move_unit", json!({
        "mission_id": mission_id, "placement_id": placement_id, "x": 300 << 19, "z": 400 << 19
    })));
    assert_eq!(tool_json(&response)["diff"]["op"], "move_unit");

    // validate (static only — assets may be absent)
    let response = http.mcp(&token, &rpc_tool(4, "validate_mission", json!({"mission_id": mission_id})));
    let report = tool_json(&response);
    assert_eq!(report["errors"], 0, "{report}");

    // save_mission writes the loose bundle files to <data>/missions/<id>/.
    let response = http.mcp(&token, &rpc_tool(5, "save_mission", json!({"mission_id": mission_id})));
    let saved = tool_json(&response);
    let files: Vec<String> = saved["saved"].as_array().unwrap().iter().map(|file| file.as_str().unwrap().to_string()).collect();
    assert!(files.iter().any(|file| file == "TST01.MIS"), "{files:?}");
    assert!(files.iter().any(|file| file == "TST01.POS"), "{files:?}");

    // The saved .MIS re-parses via the canonical reader.
    let dir = state.config.data_dir.join("missions").join(&mission_id);
    let mis = std::fs::read_to_string(dir.join("TST01.MIS")).unwrap();
    let mission = cg_mission::parse(&mis).unwrap();
    assert_eq!(mission.ai_files, vec!["PLAYER".to_string()]);

    // delete_unit cleans up.
    let response = http.mcp(&token, &rpc_tool(6, "delete_unit", json!({"mission_id": mission_id, "placement_id": placement_id})));
    assert_eq!(tool_json(&response)["diff"]["op"], "delete_unit");

    // Mutating MCP calls record the authorization scope used for the action.
    let audit: Value = serde_json::from_str(&http.get("/api/audit").body).unwrap();
    assert!(
        audit["entries"].as_array().unwrap().iter().any(|entry| {
            entry["action"] == "delete_unit"
                && entry["scope"] == "editor:write"
                && entry["remote_addr"].as_str().unwrap_or("").starts_with("127.0.0.1:")
        }),
        "{audit}"
    );
}

// ---- game protocol ------------------------------------------------------

struct Bot {
    rd: tokio::net::tcp::OwnedReadHalf,
    wr: tokio::net::tcp::OwnedWriteHalf,
    slot: u8,
    /// `mission_sha256` from JOIN_ACCEPT — lets tests compare the
    /// servable bundle hash across a lobby restart.
    mission_sha256: String,
    /// Latest verified mission bundle bytes collected through the wire
    /// sync flow.
    mission_bundle: Vec<u8>,
}

impl Bot {
    async fn join(addr: &str, lobby_id: u32, name: &str, password: &str) -> Result<Bot, String> {
        Self::join_caps(
            addr,
            lobby_id,
            name,
            password,
            &[
                "enhanced_rockets".to_string(),
                "enhanced_cannon".to_string(),
                "enhanced_hellfires".to_string(),
                proto::CAPABILITY_MISSION_SYNC.to_string(),
                proto::CAPABILITY_MULTIPLAYER.to_string(),
                proto::CAPABILITY_JOIN_AUTH.to_string(),
            ],
        )
        .await
    }

    /// Join advertising an explicit capability set; an empty slice
    /// simulates a pre-capability client.
    async fn join_caps(
        addr: &str,
        lobby_id: u32,
        name: &str,
        password: &str,
        capabilities: &[String],
    ) -> Result<Bot, String> {
        Self::join_caps_codec(
            addr,
            lobby_id,
            name,
            password,
            capabilities,
            proto::CODEC_VERSION,
        )
        .await
    }

    async fn join_caps_codec(
        addr: &str,
        lobby_id: u32,
        name: &str,
        password: &str,
        capabilities: &[String],
        codec_version: u8,
    ) -> Result<Bot, String> {
        let stream = tokio::net::TcpStream::connect(addr).await.map_err(|err| err.to_string())?;
        let (mut reader, mut writer) = stream.into_split();
        let join = JoinRequest {
            version: proto::PROTO_VERSION,
            lobby_id,
            player_name: name.to_string(),
            // Passwords are never serialized into JOIN. When the server
            // challenges, the password is used only in the local proof below.
            password: String::new(),
            mission_sha256: "skip".to_string(),
            capabilities: capabilities.to_vec(),
            codec_version,
        };
        let join_frame = Frame::json(ty::JOIN, &join);
        let join_sha256 = cg_server::security::sha256_hex(&join_frame.payload);
        proto::write_frame(&mut writer, &join_frame).await.map_err(|err| err.to_string())?;
        let mut frame = proto::read_frame(&mut reader).await.map_err(|err| err.to_string())?.ok_or("eof")?;
        if frame.ty == ty::JOIN_CHALLENGE {
            let challenge: proto::JoinChallenge = frame.parse_json().map_err(|err| err)?;
            if challenge.scheme != proto::JOIN_AUTH_SCHEME {
                return Err(format!("unsupported join auth scheme {:?}", challenge.scheme));
            }
            if challenge.join_sha256 != join_sha256 {
                return Err("join challenge transcript hash mismatch".to_string());
            }
            let salted = format!("{}{}", challenge.password_salt, password);
            let password_hash = cg_server::security::sha256_hex(salted.as_bytes());
            let proof_input = format!(
                "{}|{}|{}|{}",
                proto::JOIN_AUTH_SCHEME,
                challenge.nonce,
                challenge.join_sha256,
                password_hash
            );
            let response = cg_server::security::sha256_hex(proof_input.as_bytes());
            proto::write_frame(
                &mut writer,
                &Frame::json(ty::JOIN_AUTH, &proto::JoinAuth { response }),
            )
            .await
            .map_err(|err| err.to_string())?;
            frame = proto::read_frame(&mut reader).await.map_err(|err| err.to_string())?.ok_or("eof")?;
        }
        match frame.ty {
            ty::JOIN_ACCEPT => {
                let accept: proto::JoinAccept = frame.parse_json().map_err(|err| err)?;
                let mut bot = Bot {
                    rd: reader,
                    wr: writer,
                    slot: accept.slot,
                    mission_sha256: accept.mission_sha256.clone(),
                    mission_bundle: Vec::new(),
                };
                // The harness default is a correctly synchronized client:
                // it must complete the bundle transfer and acknowledge the
                // verified hash before READY/START tests exercise the gate.
                bot.sync_mission().await?;
                Ok(bot)
            }
            ty::JOIN_REJECT => {
                let reject: Value = frame.parse_json().unwrap_or(json!({}));
                Err(reject["reason"].as_str().unwrap_or("rejected").to_string())
            }
            other => Err(format!("unexpected frame {other:#x}")),
        }
    }

    /// Download one mission bundle, verify size and SHA-256, then send the
    /// per-player acknowledgement the server's READY/START gate requires.
    async fn sync_mission(&mut self) -> Result<(), String> {
        proto::write_frame(&mut self.wr, &Frame { ty: ty::MISSION_REQUEST, payload: Vec::new() })
            .await
            .map_err(|err| err.to_string())?;
        let mut bundle = Vec::new();
        let (size, done_sha) = loop {
            let frame = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                proto::read_frame(&mut self.rd),
            )
            .await
            .map_err(|_| "mission sync timed out".to_string())?
            .map_err(|err| err.to_string())?
            .ok_or("eof during mission sync")?;
            match frame.ty {
                ty::MISSION_CHUNK => {
                    if frame.payload.len() < 4 {
                        return Err("short MISSION_CHUNK".into());
                    }
                    let offset = u32::from_le_bytes(frame.payload[0..4].try_into().unwrap()) as usize;
                    if offset != bundle.len() {
                        return Err(format!("chunk offset {offset}, expected {}", bundle.len()));
                    }
                    bundle.extend_from_slice(&frame.payload[4..]);
                }
                ty::MISSION_DONE => {
                    if frame.payload.len() < 36 {
                        return Err("short MISSION_DONE".into());
                    }
                    let size = u32::from_le_bytes(frame.payload[0..4].try_into().unwrap()) as usize;
                    break (size, cg_server::hex::hex_encode(&frame.payload[4..36]));
                }
                _ => {}
            }
        };
        if size != bundle.len() {
            return Err(format!("mission bundle truncated: {} of {size}", bundle.len()));
        }
        let actual = cg_server::security::sha256_hex(&bundle);
        if actual != done_sha {
            return Err(format!("mission sha mismatch: local {actual}, wire {done_sha}"));
        }
        proto::write_frame(
            &mut self.wr,
            &Frame::json(
                ty::MISSION_ACK,
                &proto::MissionAck { mission_sha256: actual.clone(), error: None },
            ),
        )
        .await
        .map_err(|err| err.to_string())?;
        self.mission_sha256 = actual;
        self.mission_bundle = bundle;
        Ok(())
    }

    /// Report a visible client-side sync failure without asking the server
    /// to treat the player as synchronized.
    async fn fail_mission_sync(&mut self, error: &str) {
        proto::write_frame(
            &mut self.wr,
            &Frame::json(
                ty::MISSION_ACK,
                &proto::MissionAck {
                    mission_sha256: String::new(),
                    error: Some(error.to_string()),
                },
            ),
        )
        .await
        .unwrap();
    }

    /// Acknowledge an arbitrary hash as successfully verified; used to model
    /// a superseded transfer finishing after the lobby has moved on.
    async fn ack_mission_hash(&mut self, sha: &str) {
        proto::write_frame(
            &mut self.wr,
            &Frame::json(
                ty::MISSION_ACK,
                &proto::MissionAck { mission_sha256: sha.to_string(), error: None },
            ),
        )
        .await
        .unwrap();
    }

    async fn ready(&mut self) {
        proto::write_frame(&mut self.wr, &Frame { ty: ty::READY, payload: vec![1] }).await.unwrap();
    }

    async fn request_start(&mut self) {
        proto::write_frame(&mut self.wr, &Frame { ty: ty::START_REQUEST, payload: Vec::new() })
            .await
            .unwrap();
    }

    async fn send_frame(&mut self, ty: u8, payload: Vec<u8>) {
        proto::write_frame(&mut self.wr, &Frame { ty, payload }).await.unwrap();
    }

    /// Client-initiated disconnect (EXIT frame → server drops the socket).
    async fn exit(&mut self) {
        self.send_frame(ty::EXIT, Vec::new()).await;
    }

    /// Read frames until `pred` matches or the deadline hits.
    async fn wait_for(&mut self, ms: u64, pred: impl Fn(&Frame) -> bool) -> Option<Frame> {
        let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_millis(ms);
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return None;
            }
            match tokio::time::timeout(deadline - now, proto::read_frame(&mut self.rd)).await {
                Ok(Ok(Some(frame))) if pred(&frame) => return Some(frame),
                Ok(Ok(Some(_))) => continue,
                Ok(Ok(None)) | Err(_) => return None,
                Ok(Err(_)) => return None,
            }
        }
    }

    /// Wait for a LOBBY_STATE whose roster is entirely ready — the
    /// deterministic precursor to asserting the READY gate on
    /// START_REQUEST across per-connection tasks.
    async fn wait_all_ready(&mut self, ms: u64) -> bool {
        self.wait_for(ms, |frame| {
            frame.ty == ty::LOBBY_STATE
                && frame
                    .parse_json::<Value>()
                    .map(|state| {
                        state["roster"]
                            .as_array()
                            .map(|roster| !roster.is_empty() && roster.iter().all(|entry| entry["ready"] == true))
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
        })
        .await
        .is_some()
    }

}

async fn wait_lobby_state_matching(
    bot: &mut Bot,
    ms: u64,
    pred: impl Fn(&Value) -> bool,
) -> Option<Value> {
    let frame = bot
        .wait_for(ms, |frame| {
            frame.ty == ty::LOBBY_STATE
                && frame.parse_json::<Value>().map(|value| pred(&value)).unwrap_or(false)
        })
        .await?;
    frame.parse_json::<Value>().ok()
}

fn test_lobby_spec(name: &str, min_players: u8, max_players: u8, password: Option<&str>) -> cg_server::lobby::NewLobby {
    cg_server::lobby::NewLobby {
        name: name.to_string(),
        mode: "coop".to_string(),
        min_players,
        max_players,
        join_password: password.map(str::to_string),
        mission_ref: "custom:test".to_string(),
        mission_bytes: b"PK\x03\x04fake-bundle".to_vec(),
        mission_type: 0,
        modifiers: proto::Modifiers::default(),
        enhanced_rockets: false,
        enhanced_cannon: false,
        enhanced_hellfires: false,
        allow_enhanced_render_distance: false,
        allow_aircraft_selection: false,
        gameplay_tuning: None,
        sync_mode: "modern".to_string(),
    }
}

fn test_sync_lobby_spec(name: &str, min_players: u8, max_players: u8) -> cg_server::lobby::NewLobby {
    let mut spec = test_lobby_spec(name, min_players, max_players, None);
    spec.sync_mode = "modern".to_string();
    spec
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_capability_gate_and_start_shape() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_sync_lobby_spec("sync", 1, 10)).unwrap();

    // Mission sync alone is insufficient: a state-sync lobby additionally
    // requires explicit thin-client protocol support.
    let mission_only = [proto::CAPABILITY_MISSION_SYNC.to_string()];
    let rejected = Bot::join_caps(&addr, 1, "legacy", "", &mission_only).await;
    assert!(rejected.is_err(), "state-sync-incapable joiner must be rejected");
    let reason = rejected.err().unwrap();
    assert!(reason.contains(proto::CAPABILITY_MULTIPLAYER), "{reason}");
    assert_eq!(mgr.get(1).unwrap().player_count(), 0, "rejected joiner must not stay seated");

    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
    ];
    let mut bot = Bot::join_caps(&addr, 1, "modern", "", &caps).await.expect("sync join");
    bot.ready().await;
    assert!(bot.wait_all_ready(2000).await, "roster never all-ready");
    bot.request_start().await;
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["sync_mode"], "modern", "{start_json}");
    assert!(start_json["epoch"].is_number(), "{start_json}");
    assert_eq!(mgr.get(1).unwrap().sync_mode(), "modern");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_negotiates_exact_codec_version() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_sync_lobby_spec("codec", 1, 10)).unwrap();
    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
    ];

    let mismatched = proto::CODEC_VERSION.saturating_sub(1);
    let rejected = Bot::join_caps_codec(&addr, 1, "old-codec", "", &caps, mismatched)
        .await;
    let reason = rejected.err().expect("mismatched codec must be rejected");
    assert!(
        reason.contains(&format!("codec version {mismatched}"))
            && reason.contains(&format!("server speaks {}", proto::CODEC_VERSION)),
        "{reason}"
    );
    assert_eq!(mgr.get(1).unwrap().player_count(), 0, "rejected joiner must not stay seated");

    let _current = Bot::join_caps_codec(
        &addr,
        1,
        "current-codec",
        "",
        &caps,
        proto::CODEC_VERSION,
    )
    .await
    .expect("matching codec must join");
    assert_eq!(mgr.get(1).unwrap().player_count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_password_accept_reject() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("secret", 2, 4, Some("hunter2"))).unwrap();

    // Wrong password rejected.
    let bad = Bot::join(&addr, 1, "intruder", "wrong").await;
    assert!(bad.is_err(), "wrong password must reject");

    // Empty password also rejected (lobby has a password).
    let empty = Bot::join(&addr, 1, "intruder2", "").await;
    assert!(empty.is_err());

    // A legacy client that serializes the password into JOIN is rejected
    // before any challenge is issued; passwords must never cross the wire.
    let stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let (mut reader, mut writer) = stream.into_split();
    let plaintext_join = JoinRequest {
        version: proto::PROTO_VERSION,
        lobby_id: 1,
        player_name: "legacy".into(),
        password: "hunter2".into(),
        mission_sha256: "skip".into(),
        capabilities: vec![
            proto::CAPABILITY_MISSION_SYNC.to_string(),
            proto::CAPABILITY_MULTIPLAYER.to_string(),
            proto::CAPABILITY_JOIN_AUTH.to_string(),
        ],
        codec_version: proto::CODEC_VERSION,
    };
    proto::write_frame(&mut writer, &Frame::json(ty::JOIN, &plaintext_join)).await.unwrap();
    let frame = proto::read_frame(&mut reader).await.unwrap().unwrap();
    assert_eq!(frame.ty, ty::JOIN_REJECT);
    let reject: Value = frame.parse_json().unwrap();
    assert_eq!(reject["reason"], "plaintext join passwords are not accepted");

    // Correct password accepted through the nonce-bound proof.
    let good = Bot::join(&addr, 1, "friend", "hunter2").await;
    assert!(good.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_password_failures_are_throttled() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("throttled-secret", 1, 4, Some("hunter2"))).unwrap();

    for _ in 0..5 {
        assert!(Bot::join(&addr, 1, "intruder", "wrong").await.is_err());
    }
    let throttled = Bot::join(&addr, 1, "friend", "hunter2")
        .await
        .err()
        .expect("correct password must remain throttled after repeated failures");
    assert!(throttled.contains("too many bad join passwords"), "{throttled}");
    assert_eq!(mgr.get(1).unwrap().player_count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn max_players_limits_available_seats() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("one-seat", 1, 1, None)).unwrap();

    let _first = Bot::join(&addr, 1, "first", "").await.expect("first join");
    let second = Bot::join(&addr, 1, "second", "")
        .await
        .err()
        .expect("second join must exceed max_players");
    assert!(second.contains("lobby full"), "{second}");
    assert_eq!(mgr.get(1).unwrap().player_count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kicked_peer_gets_rejoin_cooldown_and_bad_slot_kick_is_safe() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    let lobby = mgr.create(test_lobby_spec("kicks", 1, 4, None)).unwrap();

    assert!(!lobby.kick(9), "empty in-range slot cannot be kicked");
    assert!(!lobby.kick(250), "out-of-range slot must not panic");
    let bot = Bot::join(&addr, 1, "trouble", "").await.expect("join");
    assert!(lobby.kick(bot.slot));
    let rejoin = Bot::join(&addr, 1, "trouble", "")
        .await
        .err()
        .expect("kicked peer must not instantly rejoin");
    assert!(rejoin.contains("wait before rejoining"), "{rejoin}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn chat_is_validated_and_rate_limited() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("chat", 1, 4, None)).unwrap();
    let mut alice = Bot::join(&addr, 1, "alice", "").await.expect("alice join");
    let mut bob = Bot::join(&addr, 1, "bob", "").await.expect("bob join");

    alice.send_frame(ty::CHAT, b"hello".to_vec()).await;
    let first = bob.wait_for(2000, |frame| frame.ty == ty::CHAT).await.expect("first chat");
    assert_eq!(first.payload, [vec![alice.slot], b"hello".to_vec()].concat());

    alice.send_frame(ty::CHAT, b"bad\x1bmessage".to_vec()).await;
    assert!(bob.wait_for(150, |frame| frame.ty == ty::CHAT).await.is_none(), "control chat must not broadcast");

    for index in 0..5 {
        alice.send_frame(ty::CHAT, format!("burst{index}").into_bytes()).await;
    }
    // The initial hello consumed one slot in the five-second window, so only
    // three burst messages may broadcast; the rest are dropped server-side.
    for _ in 0..3 {
        assert!(bob.wait_for(1000, |frame| frame.ty == ty::CHAT).await.is_some(), "allowed burst chat missing");
    }
    assert!(bob.wait_for(250, |frame| frame.ty == ty::CHAT).await.is_none(), "rate-limited chat broadcast");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prejoin_lobby_list_is_compact_and_bounded() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("browse", 1, 4, None)).unwrap();

    let stream = tokio::net::TcpStream::connect(&addr).await.unwrap();
    let (mut reader, mut writer) = stream.into_split();
    proto::write_frame(&mut writer, &Frame { ty: ty::LOBBY_LIST_REQ, payload: Vec::new() }).await.unwrap();
    let frame = proto::read_frame(&mut reader).await.unwrap().unwrap();
    assert_eq!(frame.ty, ty::LOBBY_LIST);
    let list: Value = frame.parse_json().unwrap();
    let lobby = &list["lobbies"][0];
    assert_eq!(lobby["name"], "browse");
    for key in ["positions", "entities", "modern_stats", "outbound_drops"] {
        assert!(lobby.get(key).is_none(), "prejoin summary leaks {key}: {lobby}");
    }

    let mut rejected = None;
    for _ in 0..4 {
        proto::write_frame(&mut writer, &Frame { ty: ty::LOBBY_LIST_REQ, payload: Vec::new() }).await.unwrap();
        let frame = proto::read_frame(&mut reader).await.unwrap().unwrap();
        if frame.ty == ty::JOIN_REJECT {
            rejected = Some(frame.parse_json::<Value>().unwrap()["reason"].as_str().unwrap_or("").to_string());
            break;
        }
    }
    assert_eq!(rejected.as_deref(), Some("too many lobby list requests"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn player_rename_updates_roster_without_clearing_ready() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("renames", 1, 4, None)).unwrap();

    let mut bot = Bot::join(&addr, 1, "before", "").await.expect("join");
    bot.ready().await;
    let slot = bot.slot;
    let ready = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"].as_array().unwrap().iter().any(|entry| {
            entry["slot"].as_u64() == Some(u64::from(slot)) && entry["ready"] == true
        })
    })
    .await;
    assert!(ready.is_some(), "ready roster snapshot");

    bot.send_frame(
        ty::RENAME,
        serde_json::to_vec(&proto::PlayerRename { name: "after".to_string() }).unwrap(),
    )
    .await;
    let renamed = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"].as_array().unwrap().iter().any(|entry| {
            entry["slot"].as_u64() == Some(u64::from(slot)) && entry["name"] == "after"
        })
    })
    .await
    .expect("renamed roster snapshot");
    let entry = renamed["roster"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["slot"].as_u64() == Some(u64::from(slot)))
        .unwrap();
    assert_eq!(entry["ready"], true, "cosmetic rename preserves readiness");
    assert_eq!(
        mgr.get(1)
            .unwrap()
            .roster()
            .iter()
            .find(|entry| entry.slot == slot)
            .unwrap()
            .name,
        "after"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_rest_and_mission_sync() {
    let state = test_state("lobbyrest");
    let host = spawn_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mut http = Http::new(&host);

    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;

    // Create a custom mission then a lobby on it.
    let response = http.post_json("/api/missions", &json!({"stem": "LBY01", "title": "Lobby Mission"}));
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_str().unwrap().to_string();
    let response = http.post_json("/api/lobbies", &json!({
        "name": "REST Lobby", "mode": "coop", "min_players": 1, "max_players": 4,
        "mission": format!("custom:{mission_id}"),
        "sync_mode": "modern",
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let lobby_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap() as u32;
    assert_eq!(http.get("/api/lobbies").status, 200);

    // Bot joins without the mission hash → requests mission sync →
    // receives chunks whose reassembly hashes to the lobby's sha256.
    let stream = tokio::net::TcpStream::connect(&game_addr).await.unwrap();
    let (mut reader, mut writer) = stream.into_split();
    let join = JoinRequest {
        version: proto::PROTO_VERSION,
        lobby_id,
        player_name: "syncer".into(),
        password: String::new(),
        mission_sha256: String::new(),
        capabilities: vec![
            proto::CAPABILITY_ENHANCED_ROCKETS.to_string(),
            proto::CAPABILITY_ENHANCED_CANNON.to_string(),
            proto::CAPABILITY_ENHANCED_HELLFIRES.to_string(),
            proto::CAPABILITY_MISSION_SYNC.to_string(),
            proto::CAPABILITY_MULTIPLAYER.to_string(),
        ],
        codec_version: proto::CODEC_VERSION,
    };
    proto::write_frame(&mut writer, &Frame::json(ty::JOIN, &join)).await.unwrap();
    let frame = proto::read_frame(&mut reader).await.unwrap().unwrap();
    assert_eq!(frame.ty, ty::JOIN_ACCEPT);
    let accept: proto::JoinAccept = frame.parse_json().unwrap();
    let expected_sha = accept.mission_sha256.clone();
    let size = accept.mission_size as usize;

    proto::write_frame(&mut writer, &Frame { ty: ty::MISSION_REQUEST, payload: vec![] }).await.unwrap();
    let mut bundle = vec![0u8; size];
    let mut filled = 0usize;
    let bundle_sha = loop {
        let frame = proto::read_frame(&mut reader).await.unwrap().unwrap();
        match frame.ty {
            ty::MISSION_CHUNK => {
                let chunk_offset = u32::from_le_bytes(frame.payload[0..4].try_into().unwrap()) as usize;
                let chunk_len = frame.payload.len() - 4;
                bundle[chunk_offset..chunk_offset + chunk_len].copy_from_slice(&frame.payload[4..]);
                filled += chunk_len;
            }
            ty::MISSION_DONE => {
                assert_eq!(u32::from_le_bytes(frame.payload[0..4].try_into().unwrap()) as usize, size);
                break cg_server::hex::hex_encode(&frame.payload[4..36]);
            }
            _ => continue,
        }
    };
    assert_eq!(filled, size);
    assert_eq!(bundle_sha, expected_sha);
    assert_eq!(&bundle[..4], b"PK\x03\x04", "served bundle is a zip");
    proto::write_frame(
        &mut writer,
        &Frame::json(ty::MISSION_ACK, &proto::MissionAck { mission_sha256: bundle_sha, error: None }),
    )
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(2);
    loop {
        let frame = tokio::time::timeout(deadline - tokio::time::Instant::now(), proto::read_frame(&mut reader))
            .await
            .expect("mission ack state timed out")
            .unwrap()
            .unwrap();
        if frame.ty == ty::LOBBY_STATE {
            let state: Value = frame.parse_json().unwrap();
            if state["roster"].as_array().unwrap().iter().any(|entry| entry["mission_synced"] == true) {
                break;
            }
        }
    }

    // Admin start/stop + kick paths.
    assert_eq!(http.post_empty(&format!("/api/lobbies/{lobby_id}/start")).status, 200);
    assert_eq!(http.post_empty(&format!("/api/lobbies/{lobby_id}/stop")).status, 200);
    assert_eq!(http.post_empty(&format!("/api/lobbies/{lobby_id}/kick/0")).status, 200);
    assert_eq!(http.request("DELETE", &format!("/api/lobbies/{lobby_id}"), None, None).status, 200);
}

#[test]
fn modifiers_death_policy_defaults_and_roundtrips() {
    // Default is the button-driven manual respawn behavior.
    let modifiers = proto::Modifiers::default();
    assert_eq!(modifiers.death_policy, "manual_respawn");
    let value = serde_json::to_value(&modifiers).unwrap();
    assert_eq!(value["death_policy"], "manual_respawn");

    // The field is absent from older payloads → serde default applies.
    let missing_fields: proto::Modifiers = serde_json::from_str("{}").unwrap();
    assert_eq!(missing_fields.death_policy, "manual_respawn");

    // Known co-op survival policies serialize verbatim; removed/unknown
    // values are rejected at lobby write boundaries rather than silently
    // selecting a behavior.
    for policy in proto::DEATH_POLICIES {
        let parsed: proto::Modifiers =
            serde_json::from_str(&format!(r#"{{"death_policy":"{policy}"}}"#)).unwrap();
        assert_eq!(parsed.death_policy, *policy);
        assert!(proto::validate_death_policy(policy).is_ok());
    }
    assert!(proto::validate_death_policy(proto::LEGACY_ORACLE_DEATH_POLICY).is_err());
    assert!(proto::validate_death_policy("bogus").is_err());
}

#[test]
fn legacy_oracle_respawn_default_migrates_to_manual_respawn() {
    let data_dir = temp_data_dir("legacy-death-policy");
    std::fs::write(
        data_dir.join("server.json"),
        r#"{"lobby_defaults":{"modifiers":{"death_policy":"oracle_respawn"}}}"#,
    )
    .unwrap();
    let data = cg_server::ServerData::load(&data_dir);
    assert_eq!(data.lobby_defaults.modifiers.death_policy, "manual_respawn");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lobby_create_defaults_to_sync_mode() {
    let state = test_state("default-sync");
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;
    let mission_id = create_custom_mission(&mut http, "MODDEF", "Default Mission");
    let response = http.post_json("/api/lobbies", &json!({
        "name": "Default Mission Lobby",
        "mode": "coop",
        "min_players": 1,
        "max_players": 4,
        "mission": format!("custom:{mission_id}"),
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let lobby_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap();
    let snapshot: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snapshot["sync_mode"], "modern", "{snapshot}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lobby_create_rejects_legacy_sync_modes() {
    let state = test_state("reject-legacy-modes");
    let host = spawn_http(state).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;
    let mission_id = create_custom_mission(&mut http, "MODEREJ", "Mode Rejection");
    for (index, sync_mode) in ["lockstep", "authoritative"].iter().enumerate() {
        let response = http.post_json("/api/lobbies", &json!({
            "name": format!("legacy-mode-{index}"),
            "mode": "coop",
            "min_players": 1,
            "max_players": 4,
            "mission": format!("custom:{mission_id}"),
            "sync_mode": sync_mode,
        }));
        assert_eq!(response.status, 400, "{sync_mode}: {}", response.body);
        assert!(
            response.body.contains("thin-client multiplayer is required"),
            "{sync_mode}: {}",
            response.body
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn last_player_exit_unbricks_running_lobby() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("unbrick", 1, 10, None)).unwrap();

    // Join → ready → start, then EXIT mid-mission.
    let mut bot = Bot::join(&addr, 1, "leaver", "").await.expect("join");
    bot.ready().await;
    bot.request_start().await;
    assert!(bot.wait_for(2000, |frame| frame.ty == ty::START).await.is_some(), "expected START");
    assert!(mgr.get(1).unwrap().is_running());

    bot.exit().await;
    // The server processes the disconnect asynchronously — poll briefly.
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(2);
    while mgr.get(1).unwrap().is_running() {
        assert!(tokio::time::Instant::now() < deadline, "lobby still running after last EXIT");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(mgr.get(1).unwrap().player_count(), 0);

    // The un-brick fix: a fresh JOIN into the same lobby must succeed.
    let mut bot2 = Bot::join(&addr, 1, "returning", "").await.expect("rejoin after mission");
    assert_eq!(bot2.slot, 0);
    bot2.ready().await;
    bot2.request_start().await;
    assert!(bot2.wait_for(2000, |frame| frame.ty == ty::START).await.is_some(), "restart after rejoin");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn start_request_gate_requires_everyone_ready() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("readygate", 1, 10, None)).unwrap();

    let mut bot_a = Bot::join(&addr, 1, "pilot-a", "").await.expect("join a");
    let mut bot_b = Bot::join(&addr, 1, "pilot-b", "").await.expect("join b");

    // One ready of two: the bare headcount no longer launches the lobby —
    // every joined player must be ready.
    bot_a.ready().await;
    bot_a.request_start().await;
    assert!(
        bot_a.wait_for(800, |frame| frame.ty == ty::START).await.is_none(),
        "START must not fire while a joined player is unready"
    );
    assert!(!mgr.get(1).unwrap().is_running());

    // Once the whole roster is ready the request launches the epoch, and
    // START carries the epoch counter and servable bundle hash.
    bot_b.ready().await;
    assert!(bot_a.wait_all_ready(3000).await, "roster all-ready");
    bot_a.request_start().await;
    let start = bot_a.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START after all-ready");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["tick"], 0, "{start_json}");
    assert_eq!(start_json["epoch"], 0, "first epoch is 0: {start_json}");
    assert_eq!(start_json["mission_sha256"].as_str().unwrap(), bot_a.mission_sha256, "{start_json}");
    assert!(bot_b.wait_for(2000, |frame| frame.ty == ty::START).await.is_some(), "b missed START");
    assert!(mgr.get(1).unwrap().is_running());
}

// ---- enhancement lobby settings -----------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_mode_must_match_mission_type_for_create_update_and_mcp() {
    let state = test_state("modecompat");
    let (_host, mut http) = admin_http(state.clone()).await;
    let coop_id = create_custom_mission(&mut http, "COOP01", "Co-op Mission");
    let melee_id = create_custom_mission(&mut http, "MELEE1", "Melee Mission");
    set_custom_mission_type(&mut http, &melee_id, 1);
    let coop_ref = format!("custom:{coop_id}");
    let melee_ref = format!("custom:{melee_id}");

    // Mission listings carry the header type the web picker needs for filtering.
    let response = http.get("/api/missions");
    assert_eq!(response.status, 200, "{}", response.body);
    let missions: Value = serde_json::from_str(&response.body).unwrap();
    let custom = missions["custom"].as_array().unwrap();
    assert_eq!(
        custom.iter().find(|mission| mission["id"] == coop_id).unwrap()["mission_type"],
        0
    );
    assert_eq!(
        custom.iter().find(|mission| mission["id"] == melee_id).unwrap()["mission_type"],
        1
    );

    // REST creation rejects both unknown modes and known-but-incompatible ones.
    let response = http.post_json("/api/lobbies", &json!({
        "name": "bad-mode",
        "mode": "deathmatch",
        "mission": coop_ref,
    }));
    assert_eq!(response.status, 400, "{}", response.body);
    assert!(response.body.contains("mode must be"), "{}", response.body);
    let response = http.post_json("/api/lobbies", &json!({
        "name": "mismatched-create",
        "mode": "melee",
        "mission": format!("custom:{coop_id}"),
    }));
    assert_eq!(response.status, 400, "{}", response.body);
    assert!(response.body.contains("requires mode"), "{}", response.body);

    // MCP creation goes through the same compatibility rule.
    let response = http.post_json("/api/tokens", &json!({"label": "lobby-admin", "scopes": ["lobby:admin"]}));
    assert_eq!(response.status, 200, "{}", response.body);
    let token = serde_json::from_str::<Value>(&response.body).unwrap()["token"].as_str().unwrap().to_string();
    let denied = http.mcp(&token, &rpc_tool(90, "create_lobby", json!({
        "name": "mcp-mismatch",
        "mode": "melee",
        "mission": format!("custom:{coop_id}"),
    })));
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    assert!(
        denied["result"]["content"][0]["text"].as_str().unwrap().contains("requires mode"),
        "{denied}"
    );

    let response = http.post_json("/api/lobbies", &json!({
        "name": "matching-create",
        "mode": "melee",
        "mission": melee_ref,
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let lobby_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap() as u32;

    // A mode-only flip or a mission-only swap would transiently disagree with
    // the mission header, so both forms are rejected atomically.
    let response = http.put_json(&format!("/api/lobbies/{lobby_id}"), &json!({"mode": "coop"}));
    assert_eq!(response.status, 400, "{}", response.body);
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"mission": format!("custom:{coop_id}")}),
    );
    assert_eq!(response.status, 400, "{}", response.body);
    let lobby = state.lobbies.get(lobby_id).unwrap();
    assert_eq!(lobby.mode(), "melee");
    assert_eq!(lobby.mission_ref(), format!("custom:{melee_id}"));

    // Supplying the compatible pair in one update is the supported admin edit.
    let response = http.put_json(&format!("/api/lobbies/{lobby_id}"), &json!({
        "mode": "coop",
        "mission": format!("custom:{coop_id}"),
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let snap: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(snap["mode"], "coop", "{snap}");
    assert_eq!(snap["mission_ref"], format!("custom:{coop_id}"), "{snap}");

    // MCP updates expose the same atomic edit: a mode-only mismatch is an
    // error, while the compatible mode+mission pair applies.
    let denied = http.mcp(&token, &rpc_tool(91, "update_lobby", json!({
        "id": lobby_id,
        "mode": "melee",
    })));
    assert_eq!(denied["result"]["isError"], true, "{denied}");
    let updated = http.mcp(&token, &rpc_tool(92, "update_lobby", json!({
        "id": lobby_id,
        "mode": "melee",
        "mission": format!("custom:{melee_id}"),
    })));
    assert_ne!(updated["result"]["isError"], true, "{updated}");
    let updated_json = tool_json(&updated);
    assert_eq!(updated_json["mode"], "melee", "{updated_json}");
    assert_eq!(updated_json["mission"], format!("custom:{melee_id}"), "{updated_json}");

    // Editing the custom document does not retroactively invalidate the
    // bundle already locked into the lobby. Restarting is the point where
    // that edited document becomes the servable bundle, so the constrained
    // lobby mode follows its new header type rather than going inconsistent.
    set_custom_mission_type(&mut http, &melee_id, 0);
    let response = http.put_json(&format!("/api/lobbies/{lobby_id}"), &json!({"mode": "melee"}));
    assert_eq!(response.status, 200, "{}", response.body);
    let response = http.post_empty(&format!("/api/lobbies/{lobby_id}/restart"));
    assert_eq!(response.status, 200, "{}", response.body);
    assert_eq!(state.lobbies.get(lobby_id).unwrap().mode(), "coop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_defaults_persist_last_used_gameplay_settings() {
    let data_dir = temp_data_dir("lobby-defaults");
    let state = AppState::init(ServerConfig {
        assets_dir: None,
        data_dir: data_dir.clone(),
        admin_bind: "127.0.0.1:0".parse().unwrap(),
        game_bind: "127.0.0.1:0".parse().unwrap(),
        web_dir: None,
        play_dir: None,
        secure_cookies: false,
    });
    let (_host, mut http) = admin_http(state.clone()).await;
    let mission_id = create_custom_mission(&mut http, "defaults", "Defaults");
    set_custom_mission_type(&mut http, &mission_id, 1);
    let mission_ref = format!("custom:{mission_id}");
    let profile = json!({
        "player": {"health": 200, "range": 100, "ammo": 100, "weapons": []},
        "allies": {"health": 100, "range": 100, "ammo": 100, "weapons": []},
        "enemies": {"health": 100, "range": 100, "ammo": 0, "weapons": ["artillery"]},
        "enemy_count": 125,
    });

    let response = http.post_json("/api/lobbies", &json!({
        "name": "defaults-source",
        "mission": mission_ref,
        "mode": "melee",
        "min_players": 2,
        "max_players": 6,
        "modifiers": {
            "ammo_multiplier": 2.0,
            "infinite_ammo": true,
            "invulnerable_players": true,
            "death_policy": "spectate_until_wipe",
        },
        "enhanced_rockets": true,
        "enhanced_cannon": true,
        "enhanced_hellfires": true,
        "allow_enhanced_render_distance": true,
        "gameplay_tuning": profile,
        "sync_mode": "modern",
    }));
    assert_eq!(response.status, 200, "{}", response.body);

    // A creation that omits every reusable gameplay option inherits the
    // last-used server-side defaults rather than the compiled stock values.
    let response = http.post_json("/api/lobbies", &json!({
        "name": "defaults-inherited",
        "mission": mission_ref,
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let inherited_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap() as u32;
    let inherited = state.lobbies.get(inherited_id).unwrap();
    assert_eq!(inherited.mode(), "melee");
    assert_eq!((inherited.min_players, inherited.max_players), (2, 6));
    assert_eq!(inherited.sync_mode(), "modern");
    assert!(inherited.enhanced_rockets());
    assert!(inherited.enhanced_cannon());
    assert!(inherited.enhanced_hellfires());
    assert!(inherited.allow_enhanced_render_distance());
    let inherited_modifiers = inherited.modifiers();
    assert!(inherited_modifiers.infinite_ammo);
    assert!(inherited_modifiers.invulnerable_players);
    assert_eq!(inherited_modifiers.death_policy, "spectate_until_wipe");
    assert_eq!(inherited_modifiers.ammo_multiplier, 2.0);
    let tuning = inherited.gameplay_tuning().expect("inherited non-stock tuning");
    assert_eq!(tuning.player.health_percent, 200);
    assert_eq!(tuning.enemies.ammo_percent, 0);
    assert_eq!(tuning.enemy_count_percent, 125);

    // Editing a waiting lobby also updates the remembered defaults. Stock
    // tuning is explicit and persists as the absence of a non-stock profile.
    let response = http.put_json(&format!("/api/lobbies/{inherited_id}"), &json!({
        "enhanced_rockets": false,
        "gameplay_tuning": null,
    }));
    assert_eq!(response.status, 200, "{}", response.body);

    // The values survive a process restart because they live in server.json.
    let reloaded = AppState::init(ServerConfig {
        assets_dir: None,
        data_dir,
        admin_bind: "127.0.0.1:0".parse().unwrap(),
        game_bind: "127.0.0.1:0".parse().unwrap(),
        web_dir: None,
        play_dir: None,
        secure_cookies: false,
    });
    let defaults = reloaded.lobby_defaults();
    assert_eq!(defaults.mode, "melee");
    assert_eq!((defaults.min_players, defaults.max_players), (2, 6));
    assert_eq!(defaults.sync_mode, "modern");
    assert!(!defaults.enhanced_rockets);
    assert!(defaults.enhanced_cannon);
    assert!(defaults.enhanced_hellfires);
    assert!(defaults.allow_enhanced_render_distance);
    assert!(defaults.gameplay_tuning.is_none());
    assert!(defaults.modifiers.infinite_ammo);
    assert!(defaults.modifiers.invulnerable_players);
    assert_eq!(defaults.modifiers.death_policy, "spectate_until_wipe");
    assert_eq!(defaults.modifiers.ammo_multiplier, 2.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gameplay_enhancement_lobby_rejects_incapable_joiner() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    let mut spec = test_lobby_spec("enhanced", 1, 10, None);
    spec.enhanced_rockets = true;
    spec.enhanced_cannon = true;
    spec.enhanced_hellfires = true;
    spec.allow_enhanced_render_distance = true;
    mgr.create(spec).unwrap();

    // A client that never advertised the capability cannot join — it
    // would simulate stock rockets beside enhanced peers.
    let bad = Bot::join_caps(&addr, 1, "legacy", "", &[]).await;
    assert!(bad.is_err(), "incapable joiner must be rejected");
    let reason = bad.err().unwrap();
    assert!(reason.contains("enhanced_rockets"), "{reason}");

    // Rocket capability alone is not sufficient for the independent cannon
    // fire-control enhancement.
    let rocket_only = Bot::join_caps(
        &addr,
        1,
        "rocket-only",
        "",
        &["enhanced_rockets".to_string()],
    )
    .await;
    assert!(rocket_only.is_err(), "cannon-incapable joiner must be rejected");
    let reason = rocket_only.err().unwrap();
    assert!(reason.contains("enhanced_cannon"), "{reason}");

    // Rocket and cannon capability together are still insufficient for the
    // independent fire-and-forget Hellfire guidance enhancement.
    let rocket_cannon_only = Bot::join_caps(
        &addr,
        1,
        "rocket-cannon-only",
        "",
        &[
            "enhanced_rockets".to_string(),
            "enhanced_cannon".to_string(),
        ],
    )
    .await;
    assert!(rocket_cannon_only.is_err(), "hellfire-incapable joiner must be rejected");
    let reason = rocket_cannon_only.err().unwrap();
    assert!(reason.contains("enhanced_hellfires"), "{reason}");

    // A capable client joins; JOIN_ACCEPT mirrors the flags and the
    // modifiers payload already carries the injected custom flags.
    let mut bot = Bot::join(&addr, 1, "capable", "").await.expect("capable join");
    bot.ready().await;
    bot.request_start().await;
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_rockets"], true, "{start_json}");
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_cannon"], true, "{start_json}");
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_hellfires"], true, "{start_json}");
    assert_eq!(start_json["allow_enhanced_render_distance"], true, "{start_json}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stock_lobby_defaults_and_start_shape() {
    let mgr = test_lobby_manager();
    let addr = spawn_game(mgr.clone()).await;
    mgr.create(test_lobby_spec("stock", 1, 10, None)).unwrap();

    // A pre-mission-sync join is rejected even in a stock lobby: it could
    // never acknowledge the bundle and would wedge the launch gate.
    let pre_sync = Bot::join_caps(&addr, 1, "pre-sync", "", &[]).await;
    assert!(pre_sync.is_err(), "pre-sync joiner must be rejected");
    let reason = pre_sync.err().unwrap();
    assert!(reason.contains(proto::CAPABILITY_MISSION_SYNC), "{reason}");
    assert_eq!(mgr.get(1).unwrap().player_count(), 0, "rejected joiner must not stay seated");

    // Enhancement-legacy join (no optional gameplay capabilities) into a
    // stock lobby stays compatible when the client implements mission sync.
    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
    ];
    let mut bot = Bot::join_caps(&addr, 1, "legacy", "", &caps).await.expect("legacy join");
    bot.ready().await;
    bot.request_start().await;
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    // Stock epochs pin the flag explicitly false so every peer resolves
    // the same value; the render permission defaults to denied.
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_rockets"], false, "{start_json}");
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_cannon"], false, "{start_json}");
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_hellfires"], false, "{start_json}");
    assert_eq!(start_json["allow_enhanced_render_distance"], false, "{start_json}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_update_enhancements_waiting_only_and_capability_gated() {
    let state = test_state("lobbyupd");
    let host = spawn_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;

    let response = http.post_json("/api/missions", &json!({"stem": "UPD01", "title": "Update"}));
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_str().unwrap().to_string();
    let response = http.post_json("/api/lobbies", &json!({
        "name": "Update Lobby", "mode": "coop", "min_players": 1, "max_players": 4,
        "mission": format!("custom:{mission_id}"),
        "sync_mode": "modern",
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let lobby_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap() as u32;

    // Death policy is a waiting-lobby gameplay edit: the removed Oracle
    // value and unknown values are rejected, while a valid value is exposed
    // in the lobby snapshot and carried into START unchanged.
    for legacy_or_unknown in [proto::LEGACY_ORACLE_DEATH_POLICY, "bogus"] {
        let response = http.request(
            "PUT",
            &format!("/api/lobbies/{lobby_id}"),
            Some(("application/json".into(), json!({"death_policy": legacy_or_unknown}).to_string().into_bytes())),
            None,
        );
        assert_eq!(response.status, 400, "{}", response.body);
    }
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"death_policy": "spectate_until_wipe"}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let snap: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(snap["death_policy"], "spectate_until_wipe", "{snap}");

    // Enhancement-incapable bot sits in the lobby; enabling rockets must refuse.
    let mission_caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
    ];
    let mut legacy = Bot::join_caps(&game_addr, lobby_id, "legacy", "", &mission_caps).await.expect("join");
    legacy.ready().await;
    assert!(legacy.wait_all_ready(2000).await, "roster never all-ready");
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"death_policy": "manual_respawn"}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let snap: Value = serde_json::from_str(&response.body).unwrap();
    assert!(
        snap["roster"].as_array().unwrap().iter().all(|entry| entry["ready"] == false),
        "death-policy edit must clear ready flags: {snap}"
    );
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"death_policy": "spectate_until_wipe"}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);

    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"enhanced_rockets": true}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 409, "{}", response.body);
    assert!(response.body.contains("capability"), "{}", response.body);
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"enhanced_cannon": true}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 409, "{}", response.body);
    assert!(response.body.contains("enhanced_cannon"), "{}", response.body);
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"enhanced_hellfires": true}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 409, "{}", response.body);
    assert!(response.body.contains("enhanced_hellfires"), "{}", response.body);

    // The visual permission toggles freely.
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"allow_enhanced_render_distance": true}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let snap: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(snap["allow_enhanced_render_distance"], true, "{snap}");
    assert_eq!(snap["enhanced_rockets"], false, "{snap}");
    assert_eq!(snap["enhanced_cannon"], false, "{snap}");
    assert_eq!(snap["enhanced_hellfires"], false, "{snap}");

    // Once the incapable player leaves, the gameplay option can enable —
    // and a fresh START carries it.
    legacy.exit().await;
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(2);
    while state.lobbies.get(lobby_id).unwrap().player_count() != 0 {
        assert!(tokio::time::Instant::now() < deadline, "legacy player still seated");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some((
            "application/json".into(),
            json!({"enhanced_rockets": true, "enhanced_cannon": true, "enhanced_hellfires": true}).to_string().into_bytes(),
        )),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);

    // While running the settings are frozen: start, then PUT → 409.
    let mut bot = Bot::join(&game_addr, lobby_id, "capable", "").await.expect("join");
    bot.ready().await;
    bot.request_start().await;
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_rockets"], true, "{start_json}");
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_cannon"], true, "{start_json}");
    assert_eq!(start_json["modifiers"]["custom_flags"]["enhanced_hellfires"], true, "{start_json}");
    assert_eq!(start_json["modifiers"]["death_policy"], "spectate_until_wipe", "{start_json}");
    assert_eq!(start_json["allow_enhanced_render_distance"], true, "{start_json}");
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"enhanced_rockets": false}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 409, "running lobby must reject updates: {}", response.body);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gameplay_tuning_lobby_edit_gate_start_and_freeze() {
    let state = test_state("tuning");
    let host = spawn_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mut http = Http::new(&host);
    let response = http.post_json("/api/auth/login", &json!({"password": "s3cret-password"}));
    http.cookie = response.set_cookie;

    let response = http.post_json("/api/missions", &json!({"stem": "TUN01", "title": "Tuning"}));
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_str().unwrap().to_string();
    let response = http.post_json("/api/lobbies", &json!({
        "name": "Tuning Lobby", "mode": "coop", "min_players": 1, "max_players": 4,
        "mission": format!("custom:{mission_id}"),
        "sync_mode": "modern",
    }));
    assert_eq!(response.status, 200, "{}", response.body);
    let lobby_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"].as_u64().unwrap() as u32;

    // Stock by default: snapshots carry no profile and START emits no
    // `tuning` key, so even pre-capability clients simulate stock.
    let lobby = state.lobbies.get(lobby_id).unwrap();
    assert!(lobby.gameplay_tuning().is_none());
    assert!(lobby.snapshot_json()["gameplay_tuning"].is_null());

    // Malformed profiles are rejected before any mutation.
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"gameplay_tuning": {"enemies": {"health": 30}}}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 400, "{}", response.body);
    assert!(state.lobbies.get(lobby_id).unwrap().gameplay_tuning().is_none());

    // A capable player readies, then the admin applies a non-stock
    // profile: ready flags clear so nobody launches under unseen settings.
    let caps = vec![
        proto::CAPABILITY_ENHANCED_ROCKETS.to_string(),
        proto::CAPABILITY_ENHANCED_CANNON.to_string(),
        proto::CAPABILITY_ENHANCED_HELLFIRES.to_string(),
        proto::CAPABILITY_GAMEPLAY_TUNING.to_string(),
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
    ];
    let mut bot = Bot::join_caps(&game_addr, lobby_id, "tuned", "", &caps).await.expect("join");
    bot.ready().await;
    assert!(bot.wait_all_ready(2000).await, "roster never all-ready");
    let profile = json!({
        "player": {"health": 200, "range": 100, "ammo": 50, "weapons": ["cannon"]},
        "enemies": {"health": 25, "range": 400, "ammo": 0, "weapons": ["ground_missiles"]},
    });
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"gameplay_tuning": profile}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let snap: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(snap["gameplay_tuning"]["player"]["health"], 200, "{snap}");
    assert_eq!(snap["gameplay_tuning"]["enemies"]["ammo"], 0, "{snap}");
    // Ready cleared by the edit; the player must reconfirm.
    let roster = &snap["roster"];
    assert!(
        roster.as_array().unwrap().iter().all(|entry| entry["ready"] == false),
        "tuning edit must clear ready flags: {snap}"
    );

    // An incapable joiner is now rejected at the door.
    let bad = Bot::join_caps(&game_addr, lobby_id, "legacy", "", &[]).await;
    assert!(bad.is_err(), "incapable joiner must be rejected");
    assert!(bad.err().unwrap().contains("gameplay_tuning"));

    // Re-ready and START: every peer receives the identical locked
    // profile inside modifiers.tuning.
    bot.ready().await;
    bot.request_start().await;
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["modifiers"]["tuning"]["player"]["health"], 200, "{start_json}");
    assert_eq!(start_json["modifiers"]["tuning"]["enemies"]["weapons"], json!(["ground_missiles"]), "{start_json}");
    assert_eq!(start_json["modifiers"]["tuning"]["allies"]["health"], 100, "{start_json}");

    // Late edits are rejected while the epoch runs.
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"gameplay_tuning": {"player": {"health": 25}}}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 409, "running lobby must reject tuning edits: {}", response.body);

    // Resetting to an all-stock profile normalizes back to no key.
    state.lobbies.get(lobby_id).unwrap().stop();
    let deadline = tokio::time::Instant::now() + tokio::time::Duration::from_secs(3);
    loop {
        let snapshot = state.lobbies.get(lobby_id).unwrap().snapshot_json();
        if snapshot["state"] == "waiting" {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "lobby never returned to waiting");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let stock = json!({
        "player": {"health": 100, "range": 100, "ammo": 100, "weapons": []},
        "allies": {"health": 100, "range": 100, "ammo": 100, "weapons": []},
        "enemies": {"health": 100, "range": 100, "ammo": 100, "weapons": []},
    });
    let response = http.request(
        "PUT",
        &format!("/api/lobbies/{lobby_id}"),
        Some(("application/json".into(), json!({"gameplay_tuning": stock}).to_string().into_bytes())),
        None,
    );
    assert_eq!(response.status, 200, "{}", response.body);
    assert!(state.lobbies.get(lobby_id).unwrap().gameplay_tuning().is_none());
}

/// Waiting-lobby administration is live and atomic: rename reaches the
/// already-connected roster without reconnecting, a mission swap clears
/// ready/sync state, both peers resync and reconfirm over the same sockets,
/// START carries the agreed bundle hash, and edits are fixed once running.
#[tokio::test(flavor = "multi_thread", worker_threads = 6)]
async fn lobby_rename_and_custom_mission_swap_sync_connected_clients() {
    let state = test_state("lobbyadmin");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mission_a = create_custom_mission(&mut http, "ADM01", "Admin Mission A");
    let mission_b = create_custom_mission(&mut http, "ADM02", "Admin Mission B");
    let mission_ref_a = format!("custom:{mission_a}");
    let mission_ref_b = format!("custom:{mission_b}");
    let lobby_id = create_http_lobby(&mut http, "Original Lobby", &mission_ref_a, 1);

    let mut bot_a = Bot::join(&game_addr, lobby_id, "admin-a", "").await.expect("join a");
    let mut bot_b = Bot::join(&game_addr, lobby_id, "admin-b", "").await.expect("join b");
    let original_hash = bot_a.mission_sha256.clone();
    assert_eq!(bot_a.mission_sha256, bot_b.mission_sha256, "initial peers agree on the bundle hash");
    bot_a.ready().await;
    bot_b.ready().await;
    assert!(bot_a.wait_all_ready(3000).await, "initial roster all-ready");

    // Rename only: HTTP detail/list state and both connected clients move
    // to the new display name while their mission hash stays intact.
    let response = http.put_json(&format!("/api/lobbies/{lobby_id}"), &json!({"name": "Renamed Lobby"}));
    assert_eq!(response.status, 200, "{}", response.body);
    let body: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(body["name"], "Renamed Lobby");
    for bot in [&mut bot_a, &mut bot_b] {
        let state_push = wait_lobby_state_matching(bot, 2000, |state| {
            state["name"] == "Renamed Lobby" && state["mission_ref"] == mission_ref_a
        })
        .await
        .expect("connected client received rename push");
        assert_eq!(state_push["mission_sha256"], original_hash);
    }

    // Atomicity in both invalid directions: a bad name must not apply a
    // valid mission, and an unknown mission must not apply a valid rename.
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"name": "", "mission": mission_ref_b}),
    );
    assert_eq!(response.status, 400, "{}", response.body);
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["name"], "Renamed Lobby");
    assert_eq!(snap["mission_ref"], json!(mission_ref_a.clone()));

    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"name": "Must Not Apply", "mission": "custom:missing"}),
    );
    assert_eq!(response.status, 400, "{}", response.body);
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["name"], "Renamed Lobby");
    assert_eq!(snap["mission_ref"], json!(mission_ref_a.clone()));

    // A valid multi-field update applies name+mission together. The push
    // clears both ready flags and every per-player current-hash ack.
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"name": "Mission Two Lobby", "mission": mission_ref_b}),
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let body: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(body["name"], "Mission Two Lobby");
    assert_eq!(body["mission_ref"], json!(mission_ref_b.clone()));
    assert_ne!(body["mission_sha256"], json!(original_hash.clone()));
    for bot in [&mut bot_a, &mut bot_b] {
        let state_push = wait_lobby_state_matching(bot, 2000, |state| {
            state["name"] == "Mission Two Lobby" && state["mission_ref"] == mission_ref_b
        })
        .await
        .expect("connected client received mission push");
        let roster = state_push["roster"].as_array().unwrap();
        assert_eq!(roster.len(), 2);
        assert!(roster.iter().all(|entry| entry["ready"] == false), "{state_push}");
        assert!(roster.iter().all(|entry| entry["mission_synced"] == false), "{state_push}");
    }

    // Both connected clients obtain and verify the replacement bundle on
    // the same connection, then reconfirm readiness. START is therefore
    // launched only after exact hash agreement across the roster.
    bot_a.sync_mission().await.expect("a resyncs swapped bundle");
    bot_b.sync_mission().await.expect("b resyncs swapped bundle");
    assert_eq!(bot_a.mission_sha256, bot_b.mission_sha256);
    assert_ne!(bot_a.mission_sha256, original_hash);
    bot_a.ready().await;
    bot_b.ready().await;
    assert!(bot_a.wait_all_ready(3000).await, "resynced roster all-ready");
    let response = http.post_empty(&format!("/api/lobbies/{lobby_id}/start"));
    assert_eq!(response.status, 200, "{}", response.body);
    for bot in [&mut bot_a, &mut bot_b] {
        let start = bot
            .wait_for(2000, |frame| frame.ty == ty::START)
            .await
            .expect("peer received START");
        let start_json: Value = start.parse_json().unwrap();
        assert_eq!(start_json["mission_sha256"], json!(bot.mission_sha256.clone()));
    }

    // Running lobbies are immutable through this route: neither a rename
    // nor a mission field may half-apply after START.
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"name": "Too Late", "mission": mission_ref_a}),
    );
    assert_eq!(response.status, 409, "{}", response.body);
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["name"], "Mission Two Lobby");
    assert_eq!(snap["mission_ref"], json!(mission_ref_b.clone()));

    // The administrative audit path records the successful live update.
    let audit: Value = serde_json::from_str(&http.get("/api/audit").body).unwrap();
    assert!(
        audit["entries"].as_array().unwrap().iter().any(|entry| {
            entry["action"] == "lobby_update"
                && entry["subject"] == json!(lobby_id.to_string())
                && entry["detail"].as_str().unwrap_or("").contains("Mission Two Lobby")
        }),
        "{audit}"
    );
}

/// Admin force-start is not a stale-asset escape hatch: it is blocked while
/// a seated peer has not verified the swapped bundle, a client-visible sync
/// failure is surfaced in the roster, unsynced READY is rejected, and a
/// later successful resync clears the failure and permits launch.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn force_start_waits_for_sync_and_surfaces_failure() {
    let state = test_state("syncgate");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mission_a = create_custom_mission(&mut http, "SYN01", "Sync A");
    let mission_b = create_custom_mission(&mut http, "SYN02", "Sync B");
    let lobby_id = create_http_lobby(&mut http, "Sync Gate", &format!("custom:{mission_a}"), 1);
    let mut bot = Bot::join(&game_addr, lobby_id, "syncing-pilot", "").await.expect("join");

    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"mission": format!("custom:{mission_b}")}),
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let state_push = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["mission_ref"] == format!("custom:{mission_b}")
    })
    .await
    .expect("mission push");
    assert_eq!(state_push["roster"][0]["mission_synced"], false);

    // Force-start during incomplete synchronization must fail and leave
    // the lobby waiting.
    let response = http.post_empty(&format!("/api/lobbies/{lobby_id}/start"));
    assert_eq!(response.status, 400, "{}", response.body);
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["state"], "waiting");

    // A failed download/verification is explicit and visible rather than
    // silently treated as permission to launch.
    bot.fail_mission_sync("simulated download failure").await;
    let state_push = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"][0]["mission_sync_error"] == "simulated download failure"
    })
    .await
    .expect("sync failure push");
    assert_eq!(state_push["roster"][0]["mission_synced"], false);
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["roster"][0]["mission_sync_error"], "simulated download failure");

    // READY while unsynchronized is ignored by the server.
    bot.ready().await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["roster"][0]["ready"], false, "{snap}");

    // Successful resync clears the visible failure, makes READY effective,
    // and only then permits the administrator's force-start.
    bot.sync_mission().await.expect("successful resync");
    let state_push = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"][0]["mission_synced"] == true
    })
    .await
    .expect("successful sync push");
    assert_eq!(state_push["roster"][0]["mission_sync_error"], Value::Null);

    // A superseded transfer may finish after the valid acknowledgement.
    // Its stale success hash is not a current-sync failure and must not
    // revoke the valid permission the client just earned.
    bot.ack_mission_hash("0000000000000000000000000000000000000000000000000000000000000000").await;
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let snap: Value = serde_json::from_str(&http.get(&format!("/api/lobbies/{lobby_id}")).body).unwrap();
    assert_eq!(snap["roster"][0]["mission_synced"], true, "{snap}");
    assert_eq!(snap["roster"][0]["mission_sync_error"], Value::Null, "{snap}");

    bot.ready().await;
    let state_push = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"][0]["ready"] == true
    })
    .await
    .expect("accepted ready push");
    assert_eq!(state_push["roster"][0]["mission_synced"], true);

    let response = http.post_empty(&format!("/api/lobbies/{lobby_id}/start"));
    assert_eq!(response.status, 200, "{}", response.body);
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["mission_sha256"], json!(bot.mission_sha256));
}

/// Retail mission refs use the same waiting-lobby swap path as custom
/// missions: the bundle is rebuilt from the mounted archives, pushed by
/// hash, resynchronized by the connected client, and stamped into START.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn retail_mission_swap_resyncs_connected_client() {
    let state = test_state("retailswap");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;

    // Mount minimal byte-valid archives whose Resource.pff contains one
    // canonical round-tripped retail mission bundle.
    let mut retail_doc = cg_mission_edit::MissionDocument {
        stem: "RT01".into(),
        title: "Retail Test".into(),
        ..Default::default()
    };
    retail_doc.ai_types.push("PLAYER".into());
    let resource = cg_mission_edit::export_pff(&retail_doc).unwrap();
    let empty = cg_mission_edit::pff_write::build_pff(&[("DUMMY.TXT", b"")]).unwrap();
    for (name, bytes) in [("cgold", empty), ("resource", resource)] {
        let response = http.request(
            "POST",
            &format!("/api/setup/assets/{name}"),
            Some(("application/octet-stream".into(), bytes)),
            None,
        );
        assert_eq!(response.status, 200, "{}", response.body);
    }

    let custom = create_custom_mission(&mut http, "RTL01", "Custom Start");
    let lobby_id = create_http_lobby(&mut http, "Retail Swap", &format!("custom:{custom}"), 1);
    let mut bot = Bot::join(&game_addr, lobby_id, "retail-pilot", "").await.expect("join");
    let custom_hash = bot.mission_sha256.clone();

    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"mission": "retail:RT01"}),
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let body: Value = serde_json::from_str(&response.body).unwrap();
    assert_eq!(body["mission_ref"], "retail:RT01");
    assert_ne!(body["mission_sha256"], json!(custom_hash));
    let state_push = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["mission_ref"] == "retail:RT01"
    })
    .await
    .expect("retail mission push");
    assert_eq!(state_push["roster"][0]["mission_synced"], false);

    bot.sync_mission().await.expect("retail bundle resync");
    bot.ready().await;
    assert!(
        wait_lobby_state_matching(&mut bot, 2000, |state| {
            state["roster"][0]["ready"] == true && state["roster"][0]["mission_synced"] == true
        })
        .await
        .is_some(),
        "retail-synced ready state"
    );
    let response = http.post_empty(&format!("/api/lobbies/{lobby_id}/start"));
    assert_eq!(response.status, 200, "{}", response.body);
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["mission_sha256"], json!(bot.mission_sha256));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cloned_mission_stem_drives_export_download_names() {
    let state = test_state("clonestem");
    let (_host, mut http) = admin_http(state.clone()).await;

    let mut retail_doc = cg_mission_edit::MissionDocument {
        stem: "RT01".into(),
        title: "Retail Test".into(),
        ..Default::default()
    };
    retail_doc.ai_types.push("PLAYER".into());
    let resource = cg_mission_edit::export_pff(&retail_doc).unwrap();
    let empty = cg_mission_edit::pff_write::build_pff(&[("DUMMY.TXT", b"")]).unwrap();
    for (name, bytes) in [("cgold", empty), ("resource", resource)] {
        let response = http.request(
            "POST",
            &format!("/api/setup/assets/{name}"),
            Some(("application/octet-stream".into(), bytes)),
            None,
        );
        assert_eq!(response.status, 200, "{}", response.body);
    }

    let response = http.post_json(
        "/api/missions",
        &json!({"stem": "COPY1", "title": "Copied Test", "clone": "RT01"}),
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let doc: Value = serde_json::from_str(&http.get(&format!("/api/missions/{mission_id}")).body).unwrap();
    assert_eq!(doc["stem"], "COPY1");
    assert_eq!(doc["title"], "Copied Test");

    let zip = http.get(&format!("/api/missions/{mission_id}/export.zip"));
    assert_eq!(zip.status, 200, "{}", zip.body);
    assert!(
        zip.head
            .contains("content-disposition: attachment; filename=\"COPY1 - Copied Test.zip\""),
        "{}",
        zip.head
    );
    let pff = http.get(&format!("/api/missions/{mission_id}/export.pff"));
    assert_eq!(pff.status, 200, "{}", pff.body);
    assert!(
        pff.head
            .contains("content-disposition: attachment; filename=\"COPY1 - Copied Test.pff\""),
        "{}",
        pff.head
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn export_download_filename_sanitizes_and_dedupes_title() {
    let state = test_state("dlfname");
    let (_host, mut http) = admin_http(state.clone()).await;

    let response = http.post_json(
        "/api/missions",
        &json!({"stem": "SAN01", "title": "bad\"/\\:*?\"<>|\u{1}\u{2}name  here.."}),
    );
    assert_eq!(response.status, 200, "{}", response.body);
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let zip = http.get(&format!("/api/missions/{mission_id}/export.zip"));
    assert_eq!(zip.status, 200, "{}", zip.body);
    assert!(
        zip.head
            .contains("content-disposition: attachment; filename=\"SAN01 - bad name here.zip\""),
        "{}",
        zip.head
    );

    // A title that just repeats the stem collapses back to the bare stem.
    let response = http.post_json("/api/missions", &json!({"stem": "SAN02", "title": "san02"}));
    assert_eq!(response.status, 200, "{}", response.body);
    let mission_id = serde_json::from_str::<Value>(&response.body).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let zip = http.get(&format!("/api/missions/{mission_id}/export.zip"));
    assert!(
        zip.head.contains("content-disposition: attachment; filename=\"SAN02.zip\""),
        "{}",
        zip.head
    );
}

// ---- per-player aircraft selection ----------------------------------------

async fn send_aircraft(bot: &mut Bot, aircraft: &str) {
    proto::write_frame(
        &mut bot.wr,
        &Frame::json(ty::AIRCRAFT, &proto::AircraftSelection {
            aircraft: aircraft.to_string(),
        }),
    )
    .await
    .expect("aircraft frame write");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn aircraft_selection_flow() {
    let state = test_state("aircraftflow");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mission = create_custom_mission(&mut http, "ACF01", "Aircraft Flow");
    let lobby_id = create_http_lobby(&mut http, "Aircraft", &format!("custom:{mission}"), 1);
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"allow_aircraft_selection": true}),
    );
    assert_eq!(response.status, 200, "{}", response.body);

    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
        proto::CAPABILITY_JOIN_AUTH.to_string(),
        proto::CAPABILITY_AIRCRAFT_SELECTION.to_string(),
    ];
    let mut bot = Bot::join_caps(&game_addr, lobby_id, "pilot", "", &caps)
        .await
        .expect("join");
    let accept_state = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["allow_aircraft_selection"] == true
    })
    .await
    .expect("snapshot carries the aircraft permission");

    assert!(
        accept_state["roster"][0]["aircraft"].is_null(),
        "fresh join must have no aircraft selection: {accept_state}"
    );

    send_aircraft(&mut bot, "hind").await;
    let state_push = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"][0]["aircraft"] == "hind"
    })
    .await
    .expect("roster mirrors the hind selection");
    assert_eq!(state_push["roster"][0]["aircraft"], "hind");

    // Reselecting the default Comanche clears the field so the wire
    // representation of the stock ride is the absent key.
    send_aircraft(&mut bot, "comanche").await;
    let cleared = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"][0]["aircraft"].is_null()
    })
    .await
    .expect("comanche selection clears the field");
    assert!(cleared["roster"][0]["aircraft"].is_null());

    // Unknown roster ids are rejected: the previous (empty) selection
    // survives the bogus frame.
    send_aircraft(&mut bot, "xwing").await;
    send_aircraft(&mut bot, "hind").await;
    let final_state = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["roster"][0]["aircraft"] == "hind"
    })
    .await
    .expect("hind selection sticks");
    assert_eq!(final_state["roster"][0]["aircraft"], "hind");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn player_selections_clear_only_their_own_ready_flag() {
    let state = test_state("ownready");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mission = create_custom_mission(&mut http, "ORD01", "Own Ready");
    let lobby_id = create_http_lobby(&mut http, "OwnReady", &format!("custom:{mission}"), 1);
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"allow_aircraft_selection": true}),
    );
    assert_eq!(response.status, 200, "{}", response.body);

    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
        proto::CAPABILITY_JOIN_AUTH.to_string(),
        proto::CAPABILITY_AIRCRAFT_SELECTION.to_string(),
        proto::CAPABILITY_LOADOUT_SELECTION.to_string(),
    ];
    let mut bot1 = Bot::join_caps(&game_addr, lobby_id, "alpha", "", &caps)
        .await
        .expect("alpha joins");
    let mut bot2 = Bot::join_caps(&game_addr, lobby_id, "bravo", "", &caps)
        .await
        .expect("bravo joins");

    // Alpha readies up, then bravo fiddles with aircraft and loadout
    // selections. Alpha's ready flag is alpha's own: bravo's per-player
    // choices change nothing alpha agreed to.
    bot1.ready().await;
    assert!(
        wait_lobby_state_matching(&mut bot2, 2000, |state| {
            state["roster"][0]["ready"] == true
        })
        .await
        .is_some(),
        "alpha ready mirrors to bravo"
    );

    send_aircraft(&mut bot2, "hind").await;
    assert!(
        wait_lobby_state_matching(&mut bot2, 2000, |state| {
            state["roster"][1]["aircraft"] == "hind"
        })
        .await
        .is_some(),
        "bravo aircraft selection mirrors"
    );
    proto::write_frame(
        &mut bot2.wr,
        &Frame::json(ty::LOADOUT, &proto::LoadoutSelection {
            rockets: 20,
            stingers: 2,
            hellfires: 4,
            show_efams: false,
        }),
    )
    .await
    .expect("loadout frame write");
    let final_state = wait_lobby_state_matching(&mut bot2, 2000, |state| {
        state["roster"][1]["loadout"]["hellfires"] == 4
    })
    .await
    .expect("bravo loadout selection mirrors");
    assert_eq!(
        final_state["roster"][0]["ready"], true,
        "alpha stays ready through bravo's selections: {final_state}"
    );
    assert_eq!(
        final_state["roster"][1]["ready"], false,
        "bravo's own selections clear bravo's ready: {final_state}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn aircraft_selection_requires_lobby_permission() {
    let state = test_state("aircraftdeny");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    // The lobby leaves allow_aircraft_selection unset: selections must
    // never apply no matter what the client asks for.
    let mission = create_custom_mission(&mut http, "ACD01", "Aircraft Deny");
    let lobby_id = create_http_lobby(&mut http, "No Aircraft", &format!("custom:{mission}"), 1);

    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
        proto::CAPABILITY_JOIN_AUTH.to_string(),
        proto::CAPABILITY_AIRCRAFT_SELECTION.to_string(),
    ];
    let mut bot = Bot::join_caps(&game_addr, lobby_id, "pilot", "", &caps)
        .await
        .expect("join");
    let snapshot = wait_lobby_state_matching(&mut bot, 2000, |state| {
        state["allow_aircraft_selection"] == false
    })
    .await
    .expect("snapshot denies aircraft selection");

    assert!(snapshot["roster"][0]["aircraft"].is_null(), "{snapshot}");
    send_aircraft(&mut bot, "hind").await;
    // Give the server a beat to process the frame, then verify the roster
    // never picked the aircraft up. There is no affirmative rejection
    // frame — the selection is silently refused — so confirm by absence.
    let mut frames_left = 20;
    while frames_left > 0 {
        frames_left -= 1;
        match bot.wait_for(150, |frame| frame.ty == ty::LOBBY_STATE).await {
            Some(state_frame) => {
                let state: Value = state_frame.parse_json().unwrap();
                assert!(
                    state["roster"][0]["aircraft"].is_null(),
                    "unpermitted selection must not mirror: {state}"
                );
            }
            None => break,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn aircraft_selection_start_locks_and_surfaces_in_start_json() {
    let state = test_state("aircraftstart");
    let (_host, mut http) = admin_http(state.clone()).await;
    let game_addr = spawn_game(state.lobbies.clone()).await;
    let mission = create_custom_mission(&mut http, "ACS01", "Aircraft Start");
    let lobby_id = create_http_lobby(&mut http, "Aircraft Start", &format!("custom:{mission}"), 1);
    let response = http.put_json(
        &format!("/api/lobbies/{lobby_id}"),
        &json!({"allow_aircraft_selection": true}),
    );
    assert_eq!(response.status, 200, "{}", response.body);

    let caps = [
        proto::CAPABILITY_MISSION_SYNC.to_string(),
        proto::CAPABILITY_MULTIPLAYER.to_string(),
        proto::CAPABILITY_JOIN_AUTH.to_string(),
        proto::CAPABILITY_AIRCRAFT_SELECTION.to_string(),
    ];
    let mut bot = Bot::join_caps(&game_addr, lobby_id, "pilot", "", &caps)
        .await
        .expect("join");
    send_aircraft(&mut bot, "hind").await;
    assert!(
        wait_lobby_state_matching(&mut bot, 2000, |state| {
            state["roster"][0]["aircraft"] == "hind"
        })
        .await
        .is_some(),
        "selection must mirror before start"
    );

    bot.ready().await;
    let response = http.post_empty(&format!("/api/lobbies/{lobby_id}/start"));
    assert_eq!(response.status, 200, "{}", response.body);
    let start = bot.wait_for(2000, |frame| frame.ty == ty::START).await.expect("START");
    let start_json: Value = start.parse_json().unwrap();
    assert_eq!(start_json["allow_aircraft_selection"], true, "{start_json}");
    assert!(
        start_json["roster"]
            .as_array()
            .expect("start roster")
            .iter()
            .any(|entry| entry["aircraft"] == "hind"),
        "START roster carries the aircraft selection: {start_json}"
    );
}
