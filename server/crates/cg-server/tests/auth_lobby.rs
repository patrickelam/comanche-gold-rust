//! Lobby integration test: a real `LobbyManager`, two TCP
//! clients, the server epoch thread, state input/world wire flow,
//! resync recovery, and disconnect tolerance. Runs only with the
//! `asset-tests` feature since it requires the operator-owned retail
//! archives under `server/data/assets`.

#![cfg(feature = "asset-tests")]

use cg_server::lobby::{serve_game, LobbyManager};
use cg_server::proto::{self, Frame, JoinRequest, ty};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

fn assets_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/assets");
    if dir.join("Cgold.pff").exists() && dir.join("Resource.pff").exists() {
        Some(dir)
    } else {
        eprintln!("skipping: {} not present", dir.display());
        None
    }
}

struct Bot {
    rd: tokio::net::tcp::OwnedReadHalf,
    wr: tokio::net::tcp::OwnedWriteHalf,
}

impl Bot {
    async fn join(
        addr: &str,
        lobby_id: u32,
        name: &str,
        capabilities: &[&str],
    ) -> Result<Bot, String> {
        let stream = tokio::net::TcpStream::connect(addr).await.map_err(|e| e.to_string())?;
        let (mut rd, mut wr) = stream.into_split();
        let join = JoinRequest {
            version: proto::PROTO_VERSION,
            lobby_id,
            player_name: name.to_string(),
            password: String::new(),
            mission_sha256: String::new(),
            capabilities: capabilities.iter().map(|cap| cap.to_string()).collect(),
            codec_version: proto::CODEC_VERSION,
        };
        proto::write_frame(&mut wr, &Frame::json(ty::JOIN, &join))
            .await
            .map_err(|e| e.to_string())?;
        let frame = proto::read_frame(&mut rd)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("eof")?;
        match frame.ty {
            ty::JOIN_ACCEPT => {
                let _accept: proto::JoinAccept = frame.parse_json().map_err(|e| e)?;
                // Complete the (empty) mission-bundle sync so the START
                // launch gate opens.
                proto::write_frame(&mut wr, &Frame { ty: ty::MISSION_REQUEST, payload: Vec::new() })
                    .await
                    .map_err(|e| e.to_string())?;
                loop {
                    let frame = proto::read_frame(&mut rd)
                        .await
                        .map_err(|e| e.to_string())?
                        .ok_or("eof during mission sync")?;
                    if frame.ty == ty::MISSION_DONE {
                        break;
                    }
                }
                let sha = cg_server::security::sha256_hex(&[]);
                proto::write_frame(
                    &mut wr,
                    &Frame::json(
                        ty::MISSION_ACK,
                        &proto::MissionAck { mission_sha256: sha, error: None },
                    ),
                )
                .await
                .map_err(|e| e.to_string())?;
                Ok(Bot { rd, wr })
            }
            ty::JOIN_REJECT => {
                let reject: Value = frame.parse_json().unwrap_or(Value::Null);
                Err(reject["reason"].as_str().unwrap_or("rejected").to_string())
            }
            other => Err(format!("unexpected frame {other:#x}")),
        }
    }

    async fn ready(&mut self) {
        proto::write_frame(&mut self.wr, &Frame { ty: ty::READY, payload: vec![1] })
            .await
            .unwrap();
    }

    async fn request_start(&mut self) {
        proto::write_frame(&mut self.wr, &Frame { ty: ty::START_REQUEST, payload: Vec::new() })
            .await
            .unwrap();
    }

    async fn send_state_frame(&mut self, frame_type: u8, payload: Vec<u8>) {
        proto::write_frame(&mut self.wr, &Frame { ty: frame_type, payload })
            .await
            .unwrap();
    }

    /// Read the next frame, skipping LOBBY_STATE noise.
    async fn next_frame(&mut self, timeout: Duration) -> Option<Frame> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match tokio::time::timeout(remaining, proto::read_frame(&mut self.rd)).await {
                Ok(Ok(Some(frame))) if frame.ty == ty::LOBBY_STATE => continue,
                Ok(Ok(Some(frame))) => return Some(frame),
                _ => return None,
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lobby_end_to_end() {
    let Some(dir) = assets_dir() else { return };
    let mgr = LobbyManager::new();
    mgr.set_asset_dir(dir);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve_game(listener, mgr.clone()));

    let lobby = mgr
        .create(cg_server::lobby::NewLobby {
            name: "e2e".into(),
            mode: "coop".into(),
            min_players: 2,
            max_players: 4,
            join_password: None,
            mission_ref: "retail:C1M1".into(),
            mission_bytes: Vec::new(),
            mission_type: 0,
            modifiers: proto::Modifiers::default(),
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            allow_enhanced_render_distance: false,
            gameplay_tuning: None,
            sync_mode: "modern".into(),
        })
        .unwrap();
    let lobby_id = lobby.id;

    let caps = [proto::CAPABILITY_MISSION_SYNC, proto::CAPABILITY_MULTIPLAYER];
    let mut p0 = Bot::join(&addr.to_string(), lobby_id, "p0", &caps).await.expect("p0 join");
    let mut p1 = Bot::join(&addr.to_string(), lobby_id, "p1", &caps).await.expect("p1 join");
    p0.ready().await;
    p1.ready().await;
    for _ in 0..10 {
        p0.request_start().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        if lobby.is_running() {
            break;
        }
    }
    assert!(lobby.is_running(), "lobby never started");

    let mut start0 = None;
    let mut start1 = None;
    for _ in 0..20 {
        if start0.is_none() {
            if let Some(frame) = p0.next_frame(Duration::from_secs(2)).await {
                if frame.ty == ty::START {
                    start0 = Some(frame.parse_json::<Value>().unwrap());
                }
            }
        }
        if start1.is_none() {
            if let Some(frame) = p1.next_frame(Duration::from_secs(2)).await {
                if frame.ty == ty::START {
                    start1 = Some(frame.parse_json::<Value>().unwrap());
                }
            }
        }
        if start0.is_some() && start1.is_some() {
            break;
        }
    }
    let start0 = start0.expect("p0 never received START");
    let start1 = start1.expect("p1 never received START");
    assert_eq!(start0["sync_mode"].as_str().unwrap(), "modern");
    assert_eq!(start1["sync_mode"].as_str().unwrap(), "modern");
    let epoch = start0["epoch"].as_u64().unwrap() as u32;

    // Consume the initial chunked TCP keyframe and at least one bounded world
    // delta. These bots deliberately do not UDP-bind, so the server's fallback
    // keeps the sequence-tolerant delta/ack traffic on TCP and is easy to read.
    let mut reassembler = cg_netproto::BaselineReassembler::default();
    let mut baseline = None;
    let mut saw_world_delta = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while tokio::time::Instant::now() < deadline && (baseline.is_none() || !saw_world_delta) {
        let Some(frame) = p0.next_frame(Duration::from_secs(5)).await else { break };
        match frame.ty {
            ty::BASELINE_CHUNK => {
                let chunk = cg_netproto::decode_baseline_chunk(&frame.payload).expect("baseline chunk");
                if let Some(payload) = reassembler.add_chunk(&chunk).expect("reassemble") {
                    let decoded = cg_netproto::decode_world_baseline(&payload).expect("decode baseline");
                    assert_eq!(decoded.epoch, epoch);
                    assert_eq!(decoded.lanes.len(), 2, "both frozen roster lanes must be projected");
                    baseline = Some(decoded);
                }
            }
            ty::WORLD_DELTA => {
                let delta = cg_netproto::decode_world_delta(&frame.payload).expect("decode delta");
                assert_eq!(delta.epoch, epoch);
                saw_world_delta = true;
            }
            ty::CLOSE => panic!("epoch closed during startup: {:?}", frame.payload),
            _ => {}
        }
    }
    let baseline = baseline.expect("initial baseline never completed");
    assert!(saw_world_delta, "no world delta received");

    // Administrative observer telemetry follows the same authoritative epoch:
    // both START lanes surface as live player positions in the lobby snapshot,
    // alongside the mission's non-player mobile entities.
    let mut saw_positions = false;
    let mut saw_entities = false;
    for _ in 0..30 {
        let snapshot = lobby.snapshot_json();
        if snapshot["positions"].as_array().is_some_and(|positions| {
            positions.len() == 2
                && positions
                    .iter()
                    .all(|position| position["x"].is_number() && position["z"].is_number())
        }) {
            saw_positions = true;
        }
        if snapshot["entities"].as_array().is_some_and(|entities| {
            entities.iter().any(|entity| entity["kind"].as_str() == Some("vehicle") && entity["team"].is_string())
        }) {
            saw_entities = true;
        }
        if saw_positions && saw_entities {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(saw_positions, "lobby snapshot never carried both player positions");
    assert!(saw_entities, "lobby snapshot never carried mission vehicle entities");

    p0.send_state_frame(
        ty::BASELINE_ACK,
        cg_netproto::encode_baseline_ack(&cg_netproto::BaselineAck {
            codec_version: cg_netproto::CODEC_VERSION,
            epoch,
            baseline_id: baseline.baseline_id,
            applied_server_tick: baseline.server_tick,
        }),
    )
    .await;

    // One valid continuous sample must advance the lane frontier. A following
    // codec-invalid datagram-shaped frame must be counted without corrupting
    // that lane state.
    let input = cg_netproto::Input::new(epoch, 1, cg_server::simulation_driver::NEUTRAL_RECORD);
    p0.send_state_frame(ty::INPUT, cg_netproto::encode_input(&input)).await;
    p0.send_state_frame(ty::INPUT, vec![0; cg_netproto::INPUT_LEN]).await;
    let mut saw_seq = false;
    let mut saw_continuous = false;
    let mut saw_invalid = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    while tokio::time::Instant::now() < deadline && !(saw_seq && saw_continuous && saw_invalid) {
        let Some(frame) = p0.next_frame(Duration::from_secs(2)).await else { break };
        if frame.ty == ty::INPUT_ACK {
            let ack = cg_netproto::decode_input_ack(&frame.payload).expect("decode input ack");
            assert_eq!(ack.epoch, epoch);
            saw_seq |= ack.newest_input_seq_seen >= 1;
            saw_continuous |= ack.continuous_input_seq_applied >= 1;
            saw_invalid |= ack.dropped_invalid_inputs >= 1;
        }
    }
    assert!(saw_seq, "input ack never observed sequence 1");
    assert!(saw_continuous, "continuous frontier never applied sequence 1");
    assert!(saw_invalid, "malformed input was not counted in the lane ack");

    // Resync is idempotent control-plane recovery: the answer is another
    // complete targeted baseline snapshot without disturbing the shared stream.
    p0.send_state_frame(
        ty::RESYNC_REQ,
        cg_netproto::encode_resync_request(&cg_netproto::ResyncRequest {
            codec_version: cg_netproto::CODEC_VERSION,
            epoch,
            last_baseline_id: baseline.baseline_id,
            highest_update_seq_seen: 0,
            reason: cg_netproto::RESYNC_SEQUENCE_GAP,
        }),
    )
    .await;
    let mut recovered = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && recovered.is_none() {
        let Some(frame) = p0.next_frame(Duration::from_secs(2)).await else { break };
        if frame.ty == ty::BASELINE_CHUNK {
            let chunk = cg_netproto::decode_baseline_chunk(&frame.payload).expect("recovery chunk");
            if let Some(payload) = reassembler.add_chunk(&chunk).expect("recovery reassemble") {
                let decoded = cg_netproto::decode_world_baseline(&payload).expect("decode recovery baseline");
                assert_eq!(decoded.epoch, epoch);
                assert_eq!(decoded.lanes.len(), 2);
                recovered = Some(decoded);
            }
        }
    }
    let recovered = recovered.expect("resync request never produced a complete baseline");
    assert!(recovered.server_tick >= baseline.server_tick);

    // Disconnect neutrality/non-blocking continuation: dropping p1 removes the
    // roster connection, but the frozen two-lane authoritative world keeps
    // ticking for p0 rather than hitting an input barrier.
    drop(p1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut continued = false;
    // One logical update can be split across continuation datagrams when the
    // object entries fill the first packet; the lane set for a server tick is
    // the union across every packet carrying that tick, not any one packet.
    let mut lanes_by_tick: std::collections::BTreeMap<u64, std::collections::HashSet<u8>> =
        std::collections::BTreeMap::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    while tokio::time::Instant::now() < deadline && !continued {
        let Some(frame) = p0.next_frame(Duration::from_secs(2)).await else { break };
        if frame.ty == ty::WORLD_DELTA {
            let delta = cg_netproto::decode_world_delta(&frame.payload).expect("post-disconnect delta");
            let lanes = lanes_by_tick.entry(delta.server_tick).or_default();
            for lane in &delta.lanes {
                lanes.insert(lane.lane);
            }
            if lanes_by_tick.values().filter(|lane_set| lane_set.len() == 2).count() >= 2 {
                continued = true;
            }
        }
    }
    assert!(continued, "world stream stalled or lost a frozen lane after disconnect");

    lobby.stop();
    let mut closed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(1), proto::read_frame(&mut p0.rd)).await {
            Ok(Ok(Some(frame))) if frame.ty == ty::CLOSE => {
                closed = true;
                break;
            }
            Ok(Ok(Some(_))) => {}
            _ => break,
        }
    }
    assert!(closed, "no CLOSE after lobby stop");
}

/// Entity telemetry end-to-end: the C1M3 (Air Combat) epoch surfaces enemy
/// aircraft with correct team classification, and airborne maneuvering shows
/// up as changing object positions in the lobby snapshot feed. Movement
/// magnitudes here are loiter-scale because the bot pilot never engages;
/// the assertion is only that the feed is position-faithful, not stationary.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entity_telemetry_tracks_aircraft_positions() {
    let Some(dir) = assets_dir() else { return };
    let mgr = LobbyManager::new();
    mgr.set_asset_dir(dir);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(serve_game(listener, mgr.clone()));

    let lobby = mgr
        .create(cg_server::lobby::NewLobby {
            name: "probe".into(),
            mode: "coop".into(),
            min_players: 1,
            max_players: 4,
            join_password: None,
            mission_ref: "retail:C1M3".into(),
            mission_bytes: Vec::new(),
            mission_type: 0,
            modifiers: proto::Modifiers::default(),
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            allow_enhanced_render_distance: false,
            gameplay_tuning: None,
            sync_mode: "modern".into(),
        })
        .unwrap();
    let caps = [proto::CAPABILITY_MISSION_SYNC, proto::CAPABILITY_MULTIPLAYER];
    let mut p0 = Bot::join(&addr.to_string(), lobby.id, "p0", &caps).await.expect("p0 join");
    p0.ready().await;
    for _ in 0..10 {
        p0.request_start().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        if lobby.is_running() {
            break;
        }
    }
    assert!(lobby.is_running(), "lobby never started");

    let sample = |label: &str| {
        let snapshot = lobby.snapshot_json();
        let entities = snapshot["entities"].as_array().cloned().unwrap_or_default();
        let mut kinds: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        let mut positions: std::collections::HashMap<u64, (i64, i64)> = std::collections::HashMap::new();
        for entity in &entities {
            *kinds.entry(entity["kind"].as_str().unwrap_or("?").to_string()).or_default() += 1;
            positions.insert(
                entity["id"].as_u64().unwrap_or(0),
                (entity["x"].as_i64().unwrap_or(0), entity["z"].as_i64().unwrap_or(0)),
            );
        }
        eprintln!("[{label}] entities={} kinds={kinds:?}", entities.len());
        for entity in &entities {
            if entity["kind"].as_str() == Some("aircraft") {
                eprintln!(
                    "[{label}]   aircraft id={} team={} x={} z={} alt={}",
                    entity["id"], entity["team"], entity["x"], entity["z"], entity["alt"]
                );
            }
        }
        positions
    };

    tokio::time::sleep(Duration::from_secs(2)).await;
    let first = sample("t0");
    let first_snapshot = lobby.snapshot_json();
    let first_entities = first_snapshot["entities"].as_array().cloned().unwrap_or_default();
    assert!(
        first_entities
            .iter()
            .any(|entity| entity["kind"].as_str() == Some("aircraft") && entity["team"].as_str() == Some("red")),
        "C1M3 should surface enemy aircraft in the entity feed: {first_entities:?}"
    );
    // Moving-map glyph data: mission-placed objects are type-registered, so
    // aircraft carry a nonzero object class (2 fixed-wing, 3 helicopter) and
    // every entry carries the velocity lanes the velocity-vector strokes use.
    assert!(
        first_entities.iter().any(|entity| {
            entity["kind"].as_str() == Some("aircraft") && entity["class"].as_i64().is_some_and(|class| class > 0)
        }),
        "registered aircraft should carry a nonzero object class: {first_entities:?}"
    );
    assert!(
        first_entities.iter().all(|entity| entity["vx"].is_number() && entity["vz"].is_number()),
        "every entity should carry velocity lanes: {first_entities:?}"
    );
    tokio::time::sleep(Duration::from_secs(8)).await;
    let second = sample("t1");

    let mut moved = 0usize;
    for (id, pos) in &second {
        if first.get(id).is_some_and(|previous| *previous != *pos) {
            moved += 1;
        }
    }
    assert!(moved > 0, "no entity position changed over eight seconds of epoch time");

    lobby.stop();
}
