use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// First ancestor containing the retail asset install (the worktree
/// checkouts don't carry the untracked game files - the main checkout
/// does).
fn repo_root() -> Option<PathBuf> {
    let mut dir = Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf();
    loop {
        if dir.join("game/install/Cgold.pff").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// The comanche binary produced alongside this test executable. The
/// test harness can land under `deps/` or a build-script `out/` dir, so
/// walk ancestors until a directory containing the binary turns up.
fn comanche_bin() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "comanche.exe"
    } else {
        "comanche"
    };
    let mut dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    loop {
        let binary_path = dir.join(name);
        if binary_path.is_file() {
            return Some(binary_path);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// A `comanche` binary older than the `--connect`/`--headless` feature
/// set silently ignores the flags - and the ancestor walk can find a
/// stale artifact (e.g. the gate's workspace-test step runs before its
/// harness-build step refreshes `target-*/release/comanche.exe`).
/// Scanning the binary for the flag literal discriminates without
/// spawning a process that would launch the windowed game instead.
fn supports_connect(binary_path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(binary_path) else {
        return false;
    };
    bytes
        .windows(b"--connect".len())
        .any(|window| window == b"--connect")
}

/// The prebuilt server binary: prefers the release artifact, falls back
/// to debug.
fn cg_server_bin(root: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "cg-server.exe"
    } else {
        "cg-server"
    };
    for profile in ["release", "debug"] {
        let binary_path = root.join("build/target-server").join(profile).join(name);
        if binary_path.is_file() {
            return Some(binary_path);
        }
    }
    None
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Minimal blocking HTTP/1.1 request for the admin API. Returns
/// (status, headers, body).
fn http_request(
    method: &str,
    port: u16,
    path: &str,
    body: Option<&str>,
    cookie: Option<&str>,
) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("admin connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .unwrap();
    let cookie_header = cookie
        .map(|cookie_value| format!("Cookie: {cookie_value}\r\n"))
        .unwrap_or_default();
    let body = body.unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{cookie_header}Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response_bytes = Vec::new();
    stream.read_to_end(&mut response_bytes).unwrap();
    let text = String::from_utf8_lossy(&response_bytes).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status: u16 = head
        .split_whitespace()
        .nth(1)
        .and_then(|status_str| status_str.parse().ok())
        .unwrap_or(0);
    (status, head.to_string(), body.to_string())
}

fn http_post(port: u16, path: &str, body: &str, cookie: Option<&str>) -> (u16, String, String) {
    http_request("POST", port, path, Some(body), cookie)
}

fn wait_child(child: &mut Child, deadline: Duration, what: &str) -> bool {
    let start = Instant::now();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                let mut stderr = String::new();
                if let Some(mut pipe) = child.stderr.take() {
                    use std::io::Read;
                    let _ = pipe.read_to_string(&mut stderr);
                }
                eprintln!("{what} exited {status}:\n{stderr}");
                return false;
            }
            return true;
        }
        if start.elapsed() > deadline {
            let _ = child.kill();
            panic!("{what} did not exit within {deadline:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct ServerGuard(Child);
impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Same for spawned clients: `wait_child` kills only the child it is
/// waiting on, so a panic would orphan its siblings (and their TCP
/// seats) until the test process exits.
struct ClientGuard(Child);
impl std::ops::Deref for ClientGuard {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}
impl std::ops::DerefMut for ClientGuard {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}
impl Drop for ClientGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Every e2e test spawns real `cg-server` + `comanche` processes whose
/// UDP timing and admin-port lifecycle are wall-clock sensitive. Run
/// concurrently they can starve one another badly enough to fail the
/// scenario watchdogs, so serialize them: the suite still parallelizes
/// everything else around this lock.
static E2E_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());





/// Spawn a real server and complete its admin setup/login flow. E2E
/// scenarios share this fixture but intentionally keep independent
/// temp data dirs because the admin password persists server-side.
fn spawn_admin_server(
    root: &Path,
    server_bin: &Path,
    label: &str,
) -> (ServerGuard, u16, u16, PathBuf, String) {
    let admin_port = free_port();
    let game_port = free_port();
    let work = std::env::temp_dir().join(format!(
        "comanche-e2e-{label}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&work);
    let data_dir = work.join("server-data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let mut server = Command::new(server_bin)
        .arg("serve")
        .arg("--assets")
        .arg(root.join("game/install"))
        .arg("--data")
        .arg(&data_dir)
        .arg("--admin-bind")
        .arg(format!("127.0.0.1:{admin_port}"))
        .arg("--game-bind")
        .arg(format!("127.0.0.1:{game_port}"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn cg-server");
    let ready_deadline = Instant::now() + Duration::from_secs(30);
    let ready = loop {
        if TcpStream::connect(("127.0.0.1", admin_port)).is_ok() {
            break true;
        }
        if Instant::now() > ready_deadline {
            break false;
        }
        if let Ok(Some(status)) = server.try_wait() {
            let mut stderr = String::new();
            if let Some(mut pipe) = server.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
            panic!("cg-server exited {status} before binding admin port:\n{stderr}");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(ready, "cg-server did not bind the admin port within 30s");
    let password = "e2e-admin-pass";
    let (status, _, _) = http_post(
        admin_port,
        "/api/setup",
        &format!("{{\"password\": \"{password}\"}}"),
        None,
    );
    assert_eq!(status, 200, "setup: unexpected status");
    let (status, headers, _) = http_post(
        admin_port,
        "/api/auth/login",
        &format!("{{\"password\": \"{password}\"}}"),
        None,
    );
    assert_eq!(status, 200, "login: unexpected status");
    let cookie = headers
        .lines()
        .find(|line| line.to_ascii_lowercase().starts_with("set-cookie:"))
        .and_then(|line| line.split_once(':').map(|(_, value)| value.trim()))
        .and_then(|value| value.split(';').next())
        .expect("login cookie")
        .to_string();
    (ServerGuard(server), admin_port, game_port, work, cookie)
}

fn spawn_headless_comanche_client(
    root: &Path,
    client_bin: &Path,
    game_addr: &str,
    lobby: u32,
    name: &str,
    script: &str,
    max_frames: u32,
    report: &Path,
    impairment: Option<(u64, u64, u64)>,
    render_headless: bool,
    render_extra_delay_ms: u64,
) -> ClientGuard {
    let mut command = Command::new(client_bin);
    command
        .arg("--connect")
        .arg(game_addr)
        .arg("--lobby")
        .arg(lobby.to_string())
        .arg("--name")
        .arg(name)
        .arg("--headless")
        .arg("--script")
        .arg(script)
        .arg("--max-frames")
        .arg(max_frames.to_string())
        .arg("--report")
        .arg(report)
        .current_dir(root.join("engine"))
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if render_headless {
        command.arg("--render-headless");
    }
    if render_extra_delay_ms != 0 {
        command
            .arg("--render-extra-delay-ms")
            .arg(render_extra_delay_ms.to_string());
    }
    if let Some((delay, jitter, loss)) = impairment {
        command
            .arg("--net-delay-ms")
            .arg(delay.to_string())
            .arg("--net-jitter-ms")
            .arg(jitter.to_string())
            .arg("--net-loss-pct")
            .arg(loss.to_string());
    }
    ClientGuard(command.spawn().expect("spawn comanche client"))
}

/// Run one real multiplayer headless scenario and return the client
/// reports plus the post-run lobby detail. `players` exact-matches the
/// lobby min/max so the clients' ordinary START requests launch the
/// epoch without an admin force-start.
fn run_scenario(
    label: &str,
    players: usize,
    impairment: Option<(u64, u64, u64)>,
) -> Option<(Vec<serde_json::Value>, serde_json::Value)> {
    run_scenario_script(label, players, impairment, "sortie", 700)
}

fn run_scenario_script(
    label: &str,
    players: usize,
    impairment: Option<(u64, u64, u64)>,
    script: &str,
    max_frames: u32,
) -> Option<(Vec<serde_json::Value>, serde_json::Value)> {
    run_scenario_config(label, players, impairment, script, max_frames, None)
}

fn run_scenario_config(
    label: &str,
    players: usize,
    impairment: Option<(u64, u64, u64)>,
    script: &str,
    max_frames: u32,
    modifiers: Option<serde_json::Value>,
) -> Option<(Vec<serde_json::Value>, serde_json::Value)> {
    run_scenario_transport(
        label,
        players,
        impairment,
        script,
        max_frames,
        modifiers,
        "retail:C1M1",
        false,
        0,
    )
}

fn run_scenario_transport(
    label: &str,
    players: usize,
    impairment: Option<(u64, u64, u64)>,
    script: &str,
    max_frames: u32,
    modifiers: Option<serde_json::Value>,
    mission_ref: &str,
    render_headless: bool,
    render_extra_delay_ms: u64,
) -> Option<(Vec<serde_json::Value>, serde_json::Value)> {
    let impairments = vec![impairment; players];
    run_scenario_mixed_impairment(
        label,
        players,
        &impairments,
        script,
        max_frames,
        modifiers,
        mission_ref,
        render_headless,
        render_extra_delay_ms,
    )
}

/// Scenario runner with per-client impairment profiles. Impairment is a
/// client-side network-layer property, so one client can fly a clean link
/// while a peer's datagrams are delayed/jittered/lost — the experiment
/// that isolates whether a clean player's view depends on a peer's link
/// quality.
#[allow(clippy::too_many_arguments)]
fn run_scenario_mixed_impairment(
    label: &str,
    players: usize,
    impairments: &[Option<(u64, u64, u64)>],
    script: &str,
    max_frames: u32,
    modifiers: Option<serde_json::Value>,
    mission_ref: &str,
    render_headless: bool,
    render_extra_delay_ms: u64,
) -> Option<(Vec<serde_json::Value>, serde_json::Value)> {
    let root = repo_root()?;
    let server_bin = cg_server_bin(&root)?;
    let client_bin = comanche_bin()?;
    if !supports_connect(&client_bin) {
        eprintln!("skipping e2e: comanche binary predates --connect (stale build artifact)");
        return None;
    }
    let (_server, admin_port, game_port, work, cookie) =
        spawn_admin_server(&root, &server_bin, label);
    let mut create_body = serde_json::json!({
        "name": format!("e2e-{label}"),
        "mission": mission_ref,
        "min_players": players,
        "max_players": players,
        "sync_mode": "modern",
    });
    if let Some(modifiers) = modifiers {
        create_body["modifiers"] = modifiers;
    }
    let (status, _, body) = http_post(admin_port, "/api/lobbies", &create_body.to_string(), Some(&cookie));
    assert_eq!(status, 200, "lobby create: {body}");
    let lobby = serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"]
        .as_u64()
        .unwrap() as u32;

    let game_addr = format!("127.0.0.1:{game_port}");
    let mut children = Vec::new();
    let mut report_paths = Vec::new();
    for index in 0..players {
        let report = work.join(format!("report-{index}.json"));
        report_paths.push(report.clone());
        children.push(spawn_headless_comanche_client(
            &root,
            &client_bin,
            &game_addr,
            lobby,
            &format!("e2e-{index}"),
            script,
            max_frames,
            &report,
            impairments.get(index).copied().flatten(),
            render_headless,
            render_extra_delay_ms,
        ));
    }
    for (index, child) in children.iter_mut().enumerate() {
        assert!(
            wait_child(child, Duration::from_secs(180), "client"),
            "client {index} failed"
        );
    }
    let reports = report_paths
        .iter()
        .map(|path| {
            serde_json::from_str(&std::fs::read_to_string(path).expect("report file"))
                .expect("report json")
        })
        .collect::<Vec<_>>();
    let (status, _, body) = http_request(
        "GET",
        admin_port,
        &format!("/api/lobbies/{lobby}"),
        None,
        Some(&cookie),
    );
    assert_eq!(status, 200, "lobby detail: {body}");
    let detail = serde_json::from_str::<serde_json::Value>(&body).expect("lobby detail json");
    let _ = std::fs::remove_dir_all(&work);
    Some((reports, detail))
}

fn assert_report_contract(report: &serde_json::Value, index: usize) {
    assert_eq!(report["frames"].as_u64(), Some(700), "client {index} frame count: {report}");
    assert!(report["step_error"].is_null(), "client {index} step error: {report}");
    assert_eq!(report["baseline_ready"].as_bool(), Some(true), "client {index} lost the baseline: {report}");
    assert!(
        report["baseline_ready_frames"].as_u64().unwrap_or(0) > 600,
        "client {index} baseline was late or absent: {report}"
    );
    assert!(
        report["server_tick"].as_u64().unwrap_or(0) >= 600,
        "client {index} saw too few server ticks: {report}"
    );
    assert!(
        report["prediction_response_frames"].as_u64().unwrap_or(0) > 500,
        "client {index} prediction did not respond in the same presented quantum: {report}"
    );
    assert!(
        report["prediction_pending_max"].as_u64().unwrap_or(u64::MAX) < 90,
        "client {index} input reconciliation backlog exceeded 1.5 s: {report}"
    );
    let snap_distance = 96i64 << 19;
    assert!(
        report["correction_distance_max"].as_i64().unwrap_or(i64::MAX) < snap_distance,
        "client {index} correction reached the snap discontinuity bound: {report}"
    );
    assert!(
        report["remote_update_gap_max_ticks"].as_u64().unwrap_or(u64::MAX) <= 36,
        "client {index} world updates froze for more than 0.6 s: {report}"
    );
    assert!(
        report["network_service"]["samples"].as_u64().unwrap_or(0) > 500,
        "client {index} did not exercise the production bounded network-service path: {report}"
    );
    assert!(
        report["network_ingress"]["samples"].as_u64().unwrap_or(0) > 500,
        "client {index} did not measure production ingress packet processing: {report}"
    );
    assert!(
        report["network_service"]["p99"].as_u64().unwrap_or(u64::MAX) < 4_000,
        "client {index} bounded network service monopolized presented-frame time: {report}"
    );
    assert_eq!(
        report["network_service"]["final_raw_backlog"].as_u64(),
        Some(0),
        "client {index} stranded raw world datagrams after bounded service: {report}"
    );
    assert_eq!(
        report["network_service"]["final_decoded_backlog"].as_u64(),
        Some(0),
        "client {index} stranded decoded world datagrams after bounded service: {report}"
    );
    assert!(
        report["input_ack"]["newest_input_seq_seen"].as_u64().unwrap_or(0) > 600,
        "client {index} input ack frontier did not advance: {report}"
    );
    assert!(
        report["input_ack"]["newest_edge_seq_applied"].as_u64().unwrap_or(0) > 0,
        "client {index} edge acknowledgements did not advance: {report}"
    );
    assert!(
        report["local"]["airborne"].as_bool() == Some(true),
        "client {index} never took off: {report}"
    );
    assert!(
        report["local"]["fired_ticks"].as_u64().unwrap_or(0) > 0,
        "client {index} never fired: {report}"
    );
    assert!(
        report["ordnance_objects_seen"].as_u64().unwrap_or(0) > 0,
        "client {index} observed no ordnance through the typed view: {report}"
    );
    for peer in report["peers"].as_array().cloned().unwrap_or_default() {
        assert!(
            peer["airborne"].as_bool() == Some(true),
            "client {index} peer never became airborne in the replica: {report}"
        );
        assert!(
            peer["rotor"].as_i64().unwrap_or(0) > 0,
            "client {index} peer rotor state missing: {report}"
        );
    }
}

/// Clean-link thin-client proof: two real server/client processes
/// complete the mission window with same-quantum prediction, advancing
/// input acknowledgement frontiers, live remote-player replicas, bounded
/// reconciliation, and ordnance visible through the typed view.
#[test]
fn two_client_clean_link_predicts_and_replicates() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((reports, detail)) = run_scenario("clean2", 2, None) else {
        eprintln!("skipping e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 2);
    for (index, report) in reports.iter().enumerate() {
        eprintln!(
            "pre-assert client {index}: corr_p95={} pending_max={} pending_final={} rebase_skips={} ordnance_lag={} fire_ack_lag={} ack_ordnance_lag={} ack_tick_ordnance_tick_lag={} fire_control_lag_samples/p95/max={}/{}/{} fire_frame={} ordnance_frame={} ack_tick={} ordnance_tick={} lane_priority={} ordnance_priority={}",
            report["correction_distance_p95"].as_i64().unwrap_or(-1),
            report["prediction_pending_max"].as_u64().unwrap_or(0),
            report["prediction_pending_final"].as_u64().unwrap_or(0),
            report["rebase_skips"].as_u64().unwrap_or(0),
            report["ordnance_first_seen_lag_quanta"].as_u64().unwrap_or(0),
            report["fire_to_first_ack_lag_quanta"].as_u64().unwrap_or(0),
            report["first_ack_to_ordnance_lag_quanta"].as_u64().unwrap_or(0),
            report["ack_server_tick_to_ordnance_server_tick_lag"].as_u64().unwrap_or(0),
            report["fire_control_update_transport_lag_ticks"]["samples"].as_u64().unwrap_or(0),
            report["fire_control_update_transport_lag_ticks"]["p95"].as_u64().unwrap_or(0),
            report["fire_control_update_transport_lag_ticks"]["max"].as_u64().unwrap_or(0),
            report["first_fire_frame"].as_u64().unwrap_or(0),
            report["first_local_ordnance_frame"].as_u64().unwrap_or(0),
            report["first_fire_ack_server_tick"].as_u64().unwrap_or(0),
            report["first_local_ordnance_server_tick"].as_u64().unwrap_or(0),
            report["replica"]["lane_priority_deltas"].as_u64().unwrap_or(0),
            report["replica"]["ordnance_priority_deltas"].as_u64().unwrap_or(0),
        );
        for line in report["correction_trace"].as_array().into_iter().flatten().take(20) {
            eprintln!("  trace[{index}]: {}", line.as_str().unwrap_or_default());
        }
    }
    for (index, report) in reports.iter().enumerate() {
        assert_report_contract(report, index);
        assert!(
            report["replica"]["lane_priority_deltas"].as_u64().unwrap_or(0) > 0,
            "client {index} received no fire-control lane priority fragments: {report}"
        );
        assert!(
            report["fire_control_update_transport_lag_ticks"]["samples"].as_u64().unwrap_or(0) > 0,
            "client {index} observed no fire-control lane changes for freshness measurement: {report}"
        );
        assert!(
            report["fire_control_update_transport_lag_ticks"]["p95"].as_u64().unwrap_or(u64::MAX) <= 1
                && report["fire_control_update_transport_lag_ticks"]["max"].as_u64().unwrap_or(u64::MAX) <= 2,
            "client {index} fire-control lane updates rode the slow heartbeat instead of the priority stream: {report}"
        );
        assert_eq!(
            report["input_ack"]["newest_edge_seq_applied"].as_u64().unwrap_or(0),
            report["edge_records_published"].as_u64().unwrap_or(u64::MAX),
            "clean-link dense edge frontier must reach every published edge exactly once: {report}"
        );
        // Remote-motion continuity: on a clean link, dynamic entities
        // must be interpolating between bracketing authoritative samples
        // most of the time. Permanent extrapolation means every update
        // visibly steps remote motion back onto its sampled path.
        let interp = report["replica"]["remote_interp_quanta"].as_u64().unwrap_or(0);
        let extrap = report["replica"]["remote_extrap_quanta"].as_u64().unwrap_or(0);
        assert!(
            interp > extrap,
            "client {index} remote motion is extrapolation-dominated (interp={interp} extrap={extrap}): {report}"
        );
    }
    let stats = &detail["modern_stats"];
    assert!(
        stats["tick"].as_u64().unwrap_or(0) >= 600,
        "epoch did not sustain the run: {detail}"
    );
    assert_eq!(
        stats["input_drops"].as_u64().unwrap_or(u64::MAX),
        0,
        "epoch input queue saturated on localhost: {detail}"
    );
    assert!(
        stats["update_packets"].as_u64().unwrap_or(0) > 0,
        "epoch emitted no world updates: {detail}"
    );
    assert!(
        stats["baseline_chunks"].as_u64().unwrap_or(0) > 0,
        "epoch emitted no baseline chunks: {detail}"
    );
    let stream_packets = ["coherent_updates", "ordnance_priority_updates", "lane_priority_updates"]
        .iter()
        .map(|stream| stats[stream]["packets"].as_u64().unwrap_or(0))
        .sum::<u64>();
    let stream_bytes = ["coherent_updates", "ordnance_priority_updates", "lane_priority_updates"]
        .iter()
        .map(|stream| stats[stream]["bytes"].as_u64().unwrap_or(0))
        .sum::<u64>();
    assert_eq!(
        stats["update_packets"].as_u64().unwrap_or(0),
        stream_packets,
        "world stream packet accounting does not sum to update_packets: {detail}"
    );
    assert_eq!(
        stats["update_bytes"].as_u64().unwrap_or(0),
        stream_bytes,
        "world stream byte accounting does not sum to update_bytes: {detail}"
    );
    assert!(
        stats["ordnance_priority_updates"]["packets"].as_u64().unwrap_or(0) > 0
            && stats["lane_priority_updates"]["packets"].as_u64().unwrap_or(0) > 0,
        "clean combat scenario did not exercise both priority streams: {detail}"
    );
    assert_eq!(
        stats["baseline_chunks"].as_u64().unwrap_or(0),
        stats["baseline_broadcast"]["chunks"].as_u64().unwrap_or(0)
            + stats["baseline_recovery"]["chunks"].as_u64().unwrap_or(0),
        "baseline broadcast/recovery accounting does not sum to baseline_chunks: {detail}"
    );
    let transport_clients = stats["transport_clients"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        transport_clients.len(),
        2,
        "transport accounting is missing a client row: {detail}"
    );
    for client in &transport_clients {
        assert!(
            client["udp_packets"].as_u64().unwrap_or(0) > 0
                && client["udp_bytes"].as_u64().unwrap_or(0) > 0
                && client["coherent_updates"]["packets"].as_u64().unwrap_or(0) > 0
                && client["coherent_updates"]["max_burst_packets"].as_u64().unwrap_or(0) > 0
                && client["coherent_updates"]["max_burst_bytes"].as_u64().unwrap_or(0) > 0
                && client["input_ack_packets"].as_u64().unwrap_or(0) > 0
                && client["baseline_chunks"].as_u64().unwrap_or(0) > 0,
            "incomplete per-client transport accounting: {client} in {detail}"
        );
    }
    eprintln!("clean server stats: {}", serde_json::to_string_pretty(stats).unwrap_or_default());
    for (index, report) in reports.iter().enumerate() {
        eprintln!(
            "clean client {index}: corrections p50/p95/max={}/{}/{} pending_max={} pending_final={} rebase_skips={} resyncs={} gaps={}",
            report["correction_distance_p50"].as_i64().unwrap_or(-1),
            report["correction_distance_p95"].as_i64().unwrap_or(-1),
            report["correction_distance_max"].as_i64().unwrap_or(-1),
            report["prediction_pending_max"].as_u64().unwrap_or(0),
            report["prediction_pending_final"].as_u64().unwrap_or(0),
            report["rebase_skips"].as_u64().unwrap_or(0),
            report["replica"]["resync_requests"].as_u64().unwrap_or(0),
            report["remote_update_gap_max_ticks"].as_u64().unwrap_or(0),
        );
        eprintln!(
            "  remote timeline[{index}]: interp={} extrap={} hold={}",
            report["replica"]["remote_interp_quanta"].as_u64().unwrap_or(0),
            report["replica"]["remote_extrap_quanta"].as_u64().unwrap_or(0),
            report["replica"]["remote_hold_quanta"].as_u64().unwrap_or(0),
        );
        for line in report["correction_trace"].as_array().into_iter().flatten().take(12) {
            eprintln!("  trace[{index}]: {}", line.as_str().unwrap_or_default());
        }
    }
}

/// Harsher impairment recovery proof: three real clients remain
/// interactive and converge under 60 ms delay, 40 ms jitter, and 8%
/// independent datagram loss. Sequenced input/world traffic is UDP-preferred,
/// so this exercises reorder/loss rather than only a TCP happy path.
#[test]
fn three_clients_impaired_link_recovers() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((reports, detail)) = run_scenario("impaired3", 3, Some((60, 40, 8))) else {
        eprintln!("skipping impaired e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 3);
    for (index, report) in reports.iter().enumerate() {
        assert_report_contract(report, index);
    }
    let stats = &detail["modern_stats"];
    assert!(
        stats["tick"].as_u64().unwrap_or(0) >= 600,
        "impaired epoch did not sustain the run: {detail}"
    );
    assert!(
        stats["duplicate_inputs"].as_u64().unwrap_or(0)
            + stats["obsolete_continuous_inputs"].as_u64().unwrap_or(0)
            > 0,
        "impairment never exercised duplicate/obsolete input handling: {detail}"
    );
    assert!(
        stats["update_bytes"].as_u64().unwrap_or(0) > 0
            && stats["baseline_bytes"].as_u64().unwrap_or(0) > 0,
        "bandwidth counters missing under impairment: {detail}"
    );
    eprintln!("impaired server stats: {}", serde_json::to_string_pretty(stats).unwrap_or_default());
    for (index, report) in reports.iter().enumerate() {
        eprintln!(
            "impaired client {index}: corrections p50/p95/max={}/{}/{} pending_max={} resyncs={} gaps={} delta_gaps={}",
            report["correction_distance_p50"].as_i64().unwrap_or(-1),
            report["correction_distance_p95"].as_i64().unwrap_or(-1),
            report["correction_distance_max"].as_i64().unwrap_or(-1),
            report["prediction_pending_max"].as_u64().unwrap_or(0),
            report["replica"]["resync_requests"].as_u64().unwrap_or(0),
            report["remote_update_gap_max_ticks"].as_u64().unwrap_or(0),
            report["replica"]["update_sequence_gaps"].as_u64().unwrap_or(0),
        );
    }
}

/// Peer-impairment isolation proof: client 0 flies a clean link while
/// client 1's datagrams are delayed 30 ms, jittered 20 ms, and dropped
/// at 4%. A server-authoritative thin client must not inherit a peer's
/// link quality: the clean client's ownship prediction, reconciliation
/// backlog, and correction magnitudes must stay in the clean-link
/// envelope even though the peer flying nearby is impaired.
#[test]
fn clean_client_is_unaffected_by_impaired_peer() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let impairments = [None, Some((30, 20, 4))];
    let Some((reports, detail)) = run_scenario_mixed_impairment(
        "peerimpair",
        2,
        &impairments,
        "sortie",
        700,
        None,
        "retail:C1M1",
        false,
        0,
    ) else {
        eprintln!("skipping peer-impairment e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 2);
    for (index, report) in reports.iter().enumerate() {
        assert_report_contract(report, index);
    }
    let clean = &reports[0];
    // The clean client's corrections must remain in the clean-link
    // envelope. The reference clean-link run measures p95 at roughly
    // 20-35 thousand raw units with maxima near 107 thousand; twice that
    // maximum is still far inside the smoothing regime and orders of
    // magnitude below the multi-foot teleport corrections this experiment
    // exists to exclude. The impaired peer's own corrections are allowed
    // the looser impaired envelope because its lost inputs are legitimate
    // authoritative divergence.
    assert!(
        clean["correction_distance_p95"].as_i64().unwrap_or(i64::MAX) < 150_000,
        "clean client correction p95 inherited peer impairment: {clean}"
    );
    assert!(
        clean["replica"]["resync_requests"].as_u64().unwrap_or(u64::MAX) <= 1,
        "clean client resynced because of peer impairment: {clean}"
    );
    let stats = &detail["modern_stats"];
    assert_eq!(
        stats["input_drops"].as_u64().unwrap_or(u64::MAX),
        0,
        "epoch input queue saturated: {detail}"
    );
    for (index, report) in reports.iter().enumerate() {
        eprintln!(
            "peer-impairment client {index}: corrections p50/p95/max={}/{}/{} pending_max={} resyncs={} interp={} extrap={} hold={}",
            report["correction_distance_p50"].as_i64().unwrap_or(-1),
            report["correction_distance_p95"].as_i64().unwrap_or(-1),
            report["correction_distance_max"].as_i64().unwrap_or(-1),
            report["prediction_pending_max"].as_u64().unwrap_or(0),
            report["replica"]["resync_requests"].as_u64().unwrap_or(0),
            report["replica"]["remote_interp_quanta"].as_u64().unwrap_or(0),
            report["replica"]["remote_extrap_quanta"].as_u64().unwrap_or(0),
            report["replica"]["remote_hold_quanta"].as_u64().unwrap_or(0),
        );
    }
}


/// Rendered thin-client timing proof. The normal headless driver stops at
/// the typed-view rebuild; this scenario additionally runs the real camera,
/// cockpit, terrain, object, HUD, and effects render pass once per presented
/// frame so input-to-framebuffer-completion and presented-frame interval
/// percentiles are measured rather than inferred from prediction cost alone.
#[test]
fn two_clients_rendered_input_completes_within_next_frame() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let impairments = [None, Some((30, 20, 4))];
    let Some((reports, detail)) = run_scenario_mixed_impairment(
        "rendered2",
        2,
        &impairments,
        "sortie",
        700,
        None,
        "retail:C1M1",
        true,
        0,
    ) else {
        eprintln!("skipping rendered e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 2);
    for (index, report) in reports.iter().enumerate() {
        assert_report_contract(report, index);
        assert_eq!(
            report["rendered_headless"].as_bool(),
            Some(true),
            "client {index} did not execute the rendered validation path: {report}"
        );
        let input = &report["input_to_presented_view_us"];
        let interval = &report["presented_frame_interval_us"];
        assert!(
            input["samples"].as_u64().unwrap_or(0) > 500,
            "client {index} rendered-input latency coverage missing: {report}"
        );
        assert!(
            input["p99"].as_u64().unwrap_or(u64::MAX) < 16_667,
            "client {index} rendered input did not complete within one 60 Hz frame at p99: {report}"
        );
        eprintln!(
            "rendered client {index}: input_to_framebuffer_us p50/p95/p99/max={}/{}/{}/{} frame_interval_us p50/p95/p99/max={}/{}/{}/{} network_service_us p50/p95/p99/max={}/{}/{}/{} udp_receive_us p95/max={}/{} ingress_backlog_max={}",
            input["p50"].as_u64().unwrap_or(0),
            input["p95"].as_u64().unwrap_or(0),
            input["p99"].as_u64().unwrap_or(0),
            input["max"].as_u64().unwrap_or(0),
            interval["p50"].as_u64().unwrap_or(0),
            interval["p95"].as_u64().unwrap_or(0),
            interval["p99"].as_u64().unwrap_or(0),
            interval["max"].as_u64().unwrap_or(0),
            report["network_service"]["p50"].as_u64().unwrap_or(0),
            report["network_service"]["p95"].as_u64().unwrap_or(0),
            report["network_service"]["p99"].as_u64().unwrap_or(0),
            report["network_service"]["max"].as_u64().unwrap_or(0),
            report["network_ingress"]["udp_receive_us"]["p95"].as_u64().unwrap_or(0),
            report["network_ingress"]["udp_receive_us"]["max"].as_u64().unwrap_or(0),
            report["network_service"]["ingress_backlog_max_packets"].as_u64().unwrap_or(0),
        );
    }
    eprintln!(
        "rendered server stats: {}",
        serde_json::to_string_pretty(&detail["modern_stats"]).unwrap_or_default()
    );
}

/// Slow-renderer isolation proof. Both thin clients execute the real
/// render pass and then spend an additional 25 ms of presentation cost
/// per displayed frame, so their presented rate falls well below the
/// server's 60 Hz simulation rate. The authoritative epoch must keep advancing,
/// network queues must stay bounded, and prediction/replication must
/// remain live instead of head-of-line blocking behind that renderer.
#[test]
fn slow_renderer_never_blocks_server_or_replication() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((reports, detail)) = run_scenario_transport(
        "slowrender2",
        2,
        None,
        "sortie",
        300,
        None,
        "retail:C1M1",
        true,
        25,
    ) else {
        eprintln!("skipping slow-renderer e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 2);
    let snap_distance = 96i64 << 19;
    for (index, report) in reports.iter().enumerate() {
            assert_eq!(report["frames"].as_u64(), Some(300), "client {index} incomplete: {report}");
        assert!(report["step_error"].is_null(), "client {index} step error: {report}");
        assert_eq!(report["rendered_headless"].as_bool(), Some(true), "client {index} did not render: {report}");
        assert_eq!(report["render_extra_delay_ms"].as_u64(), Some(25), "client {index} slow-renderer knob missing: {report}");
        assert!(
            report["baseline_ready_frames"].as_u64().unwrap_or(0) > 200,
            "client {index} baseline was late or absent: {report}"
        );
        assert!(
            report["server_tick"].as_u64().unwrap_or(0) >= 280,
            "client {index} server did not sustain real-time epoch progress while the renderer lagged: {report}"
        );
        assert!(
            report["presented_frame_interval_us"]["p50"].as_u64().unwrap_or(0) >= 25_000,
            "client {index} did not execute the slow-renderer path: {report}"
        );
        let interval_samples = report["presented_frame_interval_us"]["samples"].as_u64().unwrap_or(0);
        let over_25ms = report["presented_frame_interval_us"]["over_25ms"].as_u64().unwrap_or(0);
        assert!(
            interval_samples > 100 && over_25ms * 10 >= interval_samples * 9,
            "client {index} long-frame coverage missing: {report}"
        );
        assert!(
            report["presented_quanta"]["catchup_total"].as_u64().unwrap_or(0) > 0,
            "client {index} slow presented frames never produced shell-style catch-up quanta: {report}"
        );
        assert!(
            report["presented_quanta"]["max_per_frame"].as_u64().unwrap_or(0) >= 2,
            "client {index} never consumed multiple input quanta before one slow presentation: {report}"
        );
        assert_eq!(
            report["network_service"]["final_raw_backlog"].as_u64(),
            Some(0),
            "client {index} stranded raw world datagrams while render-bound: {report}"
        );
        assert_eq!(
            report["network_service"]["final_decoded_backlog"].as_u64(),
            Some(0),
            "client {index} stranded decoded world datagrams while render-bound: {report}"
        );
        assert!(
            report["prediction_response_frames"].as_u64().unwrap_or(0) > 120,
            "client {index} prediction stopped responding to local input: {report}"
        );
        assert!(
            report["prediction_pending_max"].as_u64().unwrap_or(u64::MAX) < 90,
            "client {index} input reconciliation backlog exceeded 1.5 s: {report}"
        );
        assert!(
            report["correction_distance_max"].as_i64().unwrap_or(i64::MAX) < snap_distance,
            "client {index} correction reached the snap discontinuity bound: {report}"
        );
        assert!(
            report["remote_update_gap_max_ticks"].as_u64().unwrap_or(u64::MAX) <= 36,
            "client {index} world updates froze for more than 0.6 s: {report}"
        );
        assert_eq!(
            report["transport"]["delta_queue_drops"].as_u64(),
            Some(0),
            "client {index} dropped world updates while render-bound: {report}"
        );
        assert_eq!(
            report["transport"]["baseline_queue_drops"].as_u64(),
            Some(0),
            "client {index} dropped baseline chunks while render-bound: {report}"
        );
        eprintln!(
            "slow-renderer client {index}: interval_us p50/p95/p99/max={}/{}/{}/{} over25ms={} catchup_total={} server_tick={} pending_max={} correction_max={} network_service_us p95/max={}/{} ingress_backlog_max={}",
            report["presented_frame_interval_us"]["p50"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p95"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p99"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["max"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["over_25ms"].as_u64().unwrap_or(0),
            report["presented_quanta"]["catchup_total"].as_u64().unwrap_or(0),
            report["server_tick"].as_u64().unwrap_or(0),
            report["prediction_pending_max"].as_u64().unwrap_or(0),
            report["correction_distance_max"].as_i64().unwrap_or(0),
            report["network_service"]["p95"].as_u64().unwrap_or(0),
            report["network_service"]["max"].as_u64().unwrap_or(0),
            report["network_service"]["ingress_backlog_max_packets"].as_u64().unwrap_or(0),
        );
    }
    let stats = &detail["modern_stats"];
    // The epoch stats `tick` field is the last periodic one-second server stats
    // sample, not a terminal tick total; the epoch stops when the test
    // roster empties before another sample is emitted. The per-client
    // newest-server-tick assertions above are the terminal evidence, while
    // this sample independently proves the authoritative loop reached the
    // render-bound portion of the run.
    assert!(
        stats["tick"].as_u64().unwrap_or(0) >= 240,
        "slow-renderer clients blocked the authoritative epoch: {detail}"
    );
    assert_eq!(
        stats["input_drops"].as_u64().unwrap_or(u64::MAX),
        0,
        "slow-renderer clients saturated the epoch input queue: {detail}"
    );
    assert_eq!(
        stats["outbound_drops"].as_u64().unwrap_or(u64::MAX),
        0,
        "slow-renderer clients overflowed the server outbound queues: {detail}"
    );
    eprintln!(
        "slow-renderer server stats: {}",
        serde_json::to_string_pretty(stats).unwrap_or_default()
    );
}

/// Object-heavy mission coverage: C1M4 is the project's measured
/// object-heavier multiplayer mission. Three thin clients run it under
/// the standard 30/20/4 impairment so snapshot chunking, delta packet
/// sizes, replica recovery, and interaction latency are exercised in a
/// world materially larger than the C1M1 smoke scenario.
#[test]
fn three_clients_object_heavy_impaired_link_recovers() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((reports, detail)) = run_scenario_transport(
        "objectheavy3",
        3,
        Some((30, 20, 4)),
        "sortie",
        700,
        None,
        "retail:C1M4",
        false,
        0,
    ) else {
        eprintln!("skipping object-heavy e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 3);
    for (index, report) in reports.iter().enumerate() {
        assert_report_contract(report, index);
        assert!(
            report["replica"]["object_entries"].as_u64().unwrap_or(0) > 20,
            "client {index} did not retain an object-heavy world replica: {report}"
        );
        eprintln!(
            "object-heavy client {index}: objects={} state_bytes={} largest_delta={} corrections p50/p95/p99/max={}/{}/{}/{} input_view_us p50/p95/p99={}/{}/{} interval_us p50/p95/p99/max={}/{}/{}/{} network_service_us p50/p95/p99/max={}/{}/{}/{} udp_receive_us p95/max={}/{} ingress_backlog_max={} ingress_oldest_backlog_us_max={} resyncs={} transport={}",
            report["replica"]["object_entries"].as_u64().unwrap_or(0),
            report["replica"]["state_bytes"].as_u64().unwrap_or(0),
            report["replica"]["largest_delta_payload"].as_u64().unwrap_or(0),
            report["correction_distance_p50"].as_i64().unwrap_or(-1),
            report["correction_distance_p95"].as_i64().unwrap_or(-1),
            report["correction_distance_p99"].as_i64().unwrap_or(-1),
            report["correction_distance_max"].as_i64().unwrap_or(-1),
            report["input_to_presented_view_us"]["p50"].as_u64().unwrap_or(0),
            report["input_to_presented_view_us"]["p95"].as_u64().unwrap_or(0),
            report["input_to_presented_view_us"]["p99"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p50"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p95"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p99"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["max"].as_u64().unwrap_or(0),
            report["network_service"]["p50"].as_u64().unwrap_or(0),
            report["network_service"]["p95"].as_u64().unwrap_or(0),
            report["network_service"]["p99"].as_u64().unwrap_or(0),
            report["network_service"]["max"].as_u64().unwrap_or(0),
            report["network_ingress"]["udp_receive_us"]["p95"].as_u64().unwrap_or(0),
            report["network_ingress"]["udp_receive_us"]["max"].as_u64().unwrap_or(0),
            report["network_service"]["ingress_backlog_max_packets"].as_u64().unwrap_or(0),
            report["network_service"]["ingress_oldest_backlog_us_max"].as_u64().unwrap_or(0),
            report["replica"]["resync_requests"].as_u64().unwrap_or(0),
            report["transport"],
        );
    }
    assert!(
        detail["modern_stats"]["tick"].as_u64().unwrap_or(0) >= 600,
        "object-heavy epoch did not sustain the run: {detail}"
    );
    eprintln!(
        "object-heavy server stats: {}",
        serde_json::to_string_pretty(&detail["modern_stats"]).unwrap_or_default()
    );
}

/// Four-client object-heavy envelope: three clean links plus one client
/// on the standard 30/20/4 impairment. This measures the same replica,
/// correction, service-time, and transport counters as the three-client
/// scenario without changing the lobby player cap.
#[test]
fn four_clients_object_heavy_one_impaired_link_recovers() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let impairments = [None, None, None, Some((30, 20, 4))];
    let Some((reports, detail)) = run_scenario_mixed_impairment(
        "objectheavy4",
        4,
        &impairments,
        "sortie",
        700,
        None,
        "retail:C1M4",
        false,
        0,
    ) else {
        eprintln!("skipping four-client object-heavy e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 4);
    for (index, report) in reports.iter().enumerate() {
        assert_report_contract(report, index);
        assert!(
            report["replica"]["object_entries"].as_u64().unwrap_or(0) > 20,
            "client {index} did not retain an object-heavy world replica: {report}"
        );
        eprintln!(
            "four-client object-heavy client {index}: objects={} state_bytes={} largest_delta={} corrections p50/p95/p99/max={}/{}/{}/{} input_view_us p50/p95/p99={}/{}/{} interval_us p50/p95/p99/max={}/{}/{}/{} network_service_us p50/p95/p99/max={}/{}/{}/{} udp_receive_us p95/max={}/{} ingress_backlog_max={} ingress_oldest_backlog_us_max={} resyncs={} transport={}",
            report["replica"]["object_entries"].as_u64().unwrap_or(0),
            report["replica"]["state_bytes"].as_u64().unwrap_or(0),
            report["replica"]["largest_delta_payload"].as_u64().unwrap_or(0),
            report["correction_distance_p50"].as_i64().unwrap_or(-1),
            report["correction_distance_p95"].as_i64().unwrap_or(-1),
            report["correction_distance_p99"].as_i64().unwrap_or(-1),
            report["correction_distance_max"].as_i64().unwrap_or(-1),
            report["input_to_presented_view_us"]["p50"].as_u64().unwrap_or(0),
            report["input_to_presented_view_us"]["p95"].as_u64().unwrap_or(0),
            report["input_to_presented_view_us"]["p99"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p50"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p95"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["p99"].as_u64().unwrap_or(0),
            report["presented_frame_interval_us"]["max"].as_u64().unwrap_or(0),
            report["network_service"]["p50"].as_u64().unwrap_or(0),
            report["network_service"]["p95"].as_u64().unwrap_or(0),
            report["network_service"]["p99"].as_u64().unwrap_or(0),
            report["network_service"]["max"].as_u64().unwrap_or(0),
            report["network_ingress"]["udp_receive_us"]["p95"].as_u64().unwrap_or(0),
            report["network_ingress"]["udp_receive_us"]["max"].as_u64().unwrap_or(0),
            report["network_service"]["ingress_backlog_max_packets"].as_u64().unwrap_or(0),
            report["network_service"]["ingress_oldest_backlog_us_max"].as_u64().unwrap_or(0),
            report["replica"]["resync_requests"].as_u64().unwrap_or(0),
            report["transport"],
        );
    }
    assert!(
        detail["modern_stats"]["tick"].as_u64().unwrap_or(0) >= 600,
        "four-client object-heavy epoch did not sustain the run: {detail}"
    );
    eprintln!(
        "four-client object-heavy server stats: {}",
        serde_json::to_string_pretty(&detail["modern_stats"]).unwrap_or_default()
    );
}

/// Terminal lifecycle proof: one sequenced end-mission command
/// reaches the authoritative sim, both thin clients observe the aggregated
/// result instead of running out their frame budget, and the lobby resets
/// to a rematchable waiting state without closing the game connections.
#[test]
fn two_client_mission_end_returns_to_lobby() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some((reports, detail)) =
        run_scenario_script("missionend2", 2, None, "endmission", 800)
    else {
        eprintln!("skipping mission-end e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 2);
    for (index, report) in reports.iter().enumerate() {
            assert!(report["step_error"].is_null(), "client {index} step error: {report}");
        assert!(report["close_reason"].is_null(), "client {index} connection closed: {report}");
        assert!(
            report["mission_result"].is_object(),
            "client {index} missed the aggregated mission result: {report}"
        );
        let frames = report["frames"].as_u64().unwrap_or(0);
        assert!(
            (300..800).contains(&frames),
            "client {index} did not exit through the terminal lifecycle window: {report}"
        );
        assert_eq!(
            report["input_ack"]["newest_edge_seq_applied"].as_u64().unwrap_or(0),
            report["edge_records_published"].as_u64().unwrap_or(u64::MAX),
            "clean-link end-mission edge must be acknowledged exactly once: {report}"
        );
    }
    assert_eq!(
        detail["state"].as_str(),
        Some("waiting"),
        "terminal lifecycle did not reset the lobby for rematch: {detail}"
    );
    assert!(
        detail["modern_stats"]["tick"].as_u64().unwrap_or(0) >= 60,
        "epoch ended before applying the terminal command: {detail}"
    );
    eprintln!("mission-end reports: {}", serde_json::to_string_pretty(&reports).unwrap_or_default());
}

/// Death/respawn lifecycle proof: terrain impact damage is
/// authoritative, the dead lane's manual respawn command travels through
/// the dense edge path, prediction resets across the teleport, and both
/// clients finish alive rather than reconciling the wreck forever.
#[test]
fn two_client_death_and_manual_respawn_recovers() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let modifiers = serde_json::json!({
        "player_damage_scale": 1000.0,
        "death_policy": "manual_respawn",
    });
    let Some((reports, detail)) = run_scenario_config(
        "respawn2",
        2,
        None,
        "crash",
        1200,
        Some(modifiers),
    ) else {
        eprintln!("skipping respawn e2e: retail assets or binaries unavailable");
        return;
    };
    assert_eq!(reports.len(), 2);
    for (index, report) in reports.iter().enumerate() {
            assert!(report["step_error"].is_null(), "client {index} step error: {report}");
        assert!(
            report["deaths_observed"].as_u64().unwrap_or(0) >= 1,
            "client {index} never observed authoritative death: {report}"
        );
        assert!(
            report["respawn_frame"].as_u64().is_some(),
            "client {index} never observed the manual respawn: {report}"
        );
        assert_eq!(
            report["local"]["alive"].as_bool(),
            Some(true),
            "client {index} did not finish alive after respawn: {report}"
        );
        assert!(
            report["dead_frames_max"].as_u64().unwrap_or(u64::MAX) < 300,
            "client {index} remained dead for more than five seconds: {report}"
        );
        assert!(
            report["prediction_snaps"].as_u64().unwrap_or(0) > 0,
            "client {index} did not explicitly snap/reset across the respawn teleport: {report}"
        );
        assert_eq!(
            report["input_ack"]["newest_edge_seq_applied"].as_u64().unwrap_or(0),
            report["edge_records_published"].as_u64().unwrap_or(u64::MAX),
            "clean-link respawn edges must all be acknowledged exactly once: {report}"
        );
    }
    assert_eq!(
        detail["modern_stats"]["input_drops"].as_u64().unwrap_or(u64::MAX),
        0,
        "epoch dropped input during death/respawn: {detail}"
    );
    assert_eq!(
        detail["modern_stats"]["malformed_inputs"].as_u64().unwrap_or(u64::MAX),
        0,
        "epoch rejected respawn command frames as malformed: {detail}"
    );
    eprintln!("respawn reports: {}", serde_json::to_string_pretty(&reports).unwrap_or_default());
}

/// In-progress reconnect proof: killing one real client neither
/// blocks the survivor nor retires its lane forever. A new process reuses
/// the vacant START slot, receives the frozen lane roster in a targeted
/// in-progress START, repairs through a missing-baseline resync, and its
/// fresh sequence-1 inputs are accepted because the server resets only
/// that lane's transport/input contract.
#[test]
fn client_disconnect_rejoins_running_mission() {
    let _e2e_guard = E2E_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(root) = repo_root() else {
        eprintln!("skipping reconnect e2e: retail assets not found above manifest dir");
        return;
    };
    let Some(server_bin) = cg_server_bin(&root) else {
        eprintln!("skipping reconnect e2e: cg-server binary unavailable");
        return;
    };
    let Some(client_bin) = comanche_bin() else {
        eprintln!("skipping reconnect e2e: comanche binary unavailable");
        return;
    };
    if !supports_connect(&client_bin) {
        eprintln!("skipping reconnect e2e: comanche binary predates --connect");
        return;
    }
    let (_server, admin_port, game_port, work, cookie) =
        spawn_admin_server(&root, &server_bin, "reconnect2");
    let create_body = serde_json::json!({
        "name": "e2e-reconnect2",
        "mission": "retail:C1M1",
        "min_players": 2,
        "max_players": 2,
        "sync_mode": "modern",
    });
    let (status, _, body) = http_post(admin_port, "/api/lobbies", &create_body.to_string(), Some(&cookie));
    assert_eq!(status, 200, "reconnect lobby create: {body}");
    let lobby = serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"]
        .as_u64()
        .unwrap() as u32;
    let game_addr = format!("127.0.0.1:{game_port}");
    let survivor_report = work.join("report-survivor.json");
    let departed_report = work.join("report-departed.json");
    let rejoin_report = work.join("report-rejoin.json");
    let mut survivor = spawn_headless_comanche_client(
        &root,
        &client_bin,
        &game_addr,
        lobby,
        "e2e-survivor",
        "sortie",
        700,
        &survivor_report,
        None,
        false,
        0,
    );
    let mut departed = spawn_headless_comanche_client(
        &root,
        &client_bin,
        &game_addr,
        lobby,
        "e2e-rejoiner",
        "sortie",
        700,
        &departed_report,
        None,
        false,
        0,
    );

    std::thread::sleep(Duration::from_secs(4));
    let (status, _, body) = http_request(
        "GET",
        admin_port,
        &format!("/api/lobbies/{lobby}"),
        None,
        Some(&cookie),
    );
    assert_eq!(status, 200, "pre-kill lobby detail: {body}");
    let pre_kill: serde_json::Value = serde_json::from_str(&body).expect("pre-kill lobby json");
    let departed_slot = pre_kill["roster"]
        .as_array()
        .and_then(|roster| {
            roster.iter().find(|entry| {
                entry["name"].as_str() == Some("e2e-rejoiner")
            })
        })
        .and_then(|entry| entry["slot"].as_u64())
        .expect("departed client slot visible before kill") as u8;
    let _ = departed.kill();
    let _ = departed.wait();
    drop(departed);
    // Give the socket-close task one second to free the lane. The later
    // assertions are the real contract; this pause only avoids racing the
    // operating system's TCP teardown ordering.
    std::thread::sleep(Duration::from_secs(1));
    let mut rejoined = spawn_headless_comanche_client(
        &root,
        &client_bin,
        &game_addr,
        lobby,
        "e2e-rejoiner",
        "sortie",
        700,
        &rejoin_report,
        None,
        false,
        0,
    );

    assert!(
        wait_child(&mut survivor, Duration::from_secs(180), "survivor"),
        "surviving client failed"
    );
    assert!(
        wait_child(&mut rejoined, Duration::from_secs(180), "rejoined client"),
        "rejoined client failed"
    );
    let survivor: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&survivor_report).expect("survivor report file"),
    )
    .expect("survivor report json");
    let rejoined: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&rejoin_report).expect("rejoin report file"),
    )
    .expect("rejoin report json");
    assert_report_contract(&survivor, 0);
    assert_report_contract(&rejoined, usize::from(departed_slot));
    assert_eq!(
        rejoined["local_lane"].as_u64(),
        Some(u64::from(departed_slot)),
        "rejoiner did not recover the departed lane: {rejoined}"
    );
    assert_eq!(
        rejoined["slot"].as_u64(),
        Some(u64::from(departed_slot)),
        "rejoiner did not occupy the exact vacated START slot: {rejoined}"
    );
    assert!(
        rejoined["replica"]["resync_requests"].as_u64().unwrap_or(0) >= 1,
        "rejoiner never used the missing-baseline recovery path: {rejoined}"
    );
    assert!(
        rejoined["server_tick"].as_u64().unwrap_or(0)
            > survivor["server_tick"].as_u64().unwrap_or(u64::MAX),
        "rejoiner did not continue the already-running epoch: survivor={survivor} rejoined={rejoined}"
    );

    let (status, _, body) = http_request(
        "GET",
        admin_port,
        &format!("/api/lobbies/{lobby}"),
        None,
        Some(&cookie),
    );
    assert_eq!(status, 200, "reconnect lobby detail: {body}");
    let detail: serde_json::Value = serde_json::from_str(&body).expect("lobby detail json");
    let stats = &detail["modern_stats"];
    assert_eq!(
        stats["malformed_inputs"].as_u64().unwrap_or(u64::MAX),
        0,
        "rejoin input was malformed: {detail}"
    );
    assert_eq!(
        stats["conflicting_inputs"].as_u64().unwrap_or(u64::MAX),
        0,
        "rejoin input conflicted with the departed connection's sequence frontier: {detail}"
    );
    assert_eq!(
        detail["state"].as_str(),
        Some("waiting"),
        "empty lobby did not reset after both clients disconnected: {detail}"
    );
    eprintln!("reconnect survivor: {}", serde_json::to_string_pretty(&survivor).unwrap_or_default());
    eprintln!("reconnect rejoined: {}", serde_json::to_string_pretty(&rejoined).unwrap_or_default());
    eprintln!("reconnect server stats: {}", serde_json::to_string_pretty(stats).unwrap_or_default());
    let _ = std::fs::remove_dir_all(&work);
}


