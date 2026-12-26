//! Transport serving for lobbies: the TCP accept loop and per-connection
//! task (`serve_game`/`connection_task`/`handle_client_frame`), the UDP
//! datagram dispatch loop (`serve_udp`). Split from `lobby.rs`; everything
//! routes through `Lobby`'s public and crate-private methods unchanged.

use super::*;
use std::collections::VecDeque;
use std::net::IpAddr;
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};

/// Datagrams larger than this are malformed — hot-path frames are tens
/// of bytes; the ceiling only guards the parse.
const UDP_MAX_DATAGRAM: usize = 2048;
const MAX_ACTIVE_TCP_CONNECTIONS: usize = 256;
const MAX_ACTIVE_TCP_CONNECTIONS_PER_IP: usize = 12;
const MAX_TCP_CONNECTS_PER_IP_PER_MINUTE: usize = 30;
const CONNECTION_RATE_TABLE_CAP: usize = 8192;

/// Admission control for the public game TCP listener. The RAII permit
/// releases active-connection counts even when the task exits through a
/// protocol error, while the connect-rate window intentionally survives
/// disconnects so connect/close churn cannot reset it.
pub(super) struct ConnectionLimiter {
    inner: Mutex<ConnectionLimiterState>,
}

#[derive(Default)]
struct ConnectionLimiterState {
    active_total: usize,
    active_per_ip: HashMap<IpAddr, usize>,
    recent_per_ip: HashMap<IpAddr, VecDeque<Instant>>,
}

pub(super) struct ConnectionPermit {
    limiter: Arc<ConnectionLimiter>,
    ip: IpAddr,
}

impl Default for ConnectionLimiter {
    fn default() -> Self {
        ConnectionLimiter {
            inner: Mutex::new(ConnectionLimiterState::default()),
        }
    }
}

impl ConnectionLimiter {
    fn try_acquire(self: &Arc<Self>, ip: IpAddr) -> Option<ConnectionPermit> {
        let now = Instant::now();
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.active_total >= MAX_ACTIVE_TCP_CONNECTIONS {
                return None;
            }
            if inner.active_per_ip.get(&ip).copied().unwrap_or(0) >= MAX_ACTIVE_TCP_CONNECTIONS_PER_IP {
                return None;
            }
            if inner.recent_per_ip.len() >= CONNECTION_RATE_TABLE_CAP && !inner.recent_per_ip.contains_key(&ip) {
                inner.recent_per_ip.retain(|_, recent| {
                    while recent.front().is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60)) {
                        recent.pop_front();
                    }
                    !recent.is_empty()
                });
                if inner.recent_per_ip.len() >= CONNECTION_RATE_TABLE_CAP && !inner.recent_per_ip.contains_key(&ip) {
                    return None;
                }
            }
            let recent = inner.recent_per_ip.entry(ip).or_default();
            while recent.front().is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60)) {
                recent.pop_front();
            }
            if recent.len() >= MAX_TCP_CONNECTS_PER_IP_PER_MINUTE {
                return None;
            }
            recent.push_back(now);
            inner.active_total += 1;
            *inner.active_per_ip.entry(ip).or_insert(0) += 1;
        }
        Some(ConnectionPermit {
            limiter: self.clone(),
            ip,
        })
    }
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        let mut inner = self.limiter.inner.lock().unwrap();
        inner.active_total = inner.active_total.saturating_sub(1);
        if let Some(count) = inner.active_per_ip.get_mut(&self.ip) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                inner.active_per_ip.remove(&self.ip);
            }
        }
    }
}

/// Fixed-window UDP admission control. Normal state input is tens of small
/// datagrams per second; these caps are intentionally generous for players
/// behind shared NAT while still dropping high-rate junk before route lookup.
pub(super) struct UdpRateLimiter {
    inner: Mutex<UdpRateLimiterState>,
}

struct UdpRateLimiterState {
    per_ip: HashMap<IpAddr, (Instant, u16)>,
    global: (Instant, u16),
}

impl Default for UdpRateLimiterState {
    fn default() -> Self {
        UdpRateLimiterState {
            per_ip: HashMap::new(),
            global: (Instant::now(), 0),
        }
    }
}

impl Default for UdpRateLimiter {
    fn default() -> Self {
        UdpRateLimiter {
            inner: Mutex::new(UdpRateLimiterState::default()),
        }
    }
}

impl UdpRateLimiter {
    const PER_IP_PER_SECOND: u16 = 512;
    const GLOBAL_PER_SECOND: u16 = 8192;
    const TABLE_CAP: usize = 8192;

    fn allow(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let mut inner = self.inner.lock().unwrap();
        if now.duration_since(inner.global.0) >= Duration::from_secs(1) {
            inner.global = (now, 0);
        }
        if inner.global.1 >= Self::GLOBAL_PER_SECOND {
            return false;
        }
        if inner.per_ip.len() >= Self::TABLE_CAP && !inner.per_ip.contains_key(&ip) {
            inner.per_ip.retain(|_, (window_start, _)| now.duration_since(*window_start) < Duration::from_secs(2));
            if inner.per_ip.len() >= Self::TABLE_CAP && !inner.per_ip.contains_key(&ip) {
                return false;
            }
        }
        let entry = inner.per_ip.entry(ip).or_insert((now, 0));
        if now.duration_since(entry.0) >= Duration::from_secs(1) {
            *entry = (now, 0);
        }
        if entry.1 >= Self::PER_IP_PER_SECOND {
            return false;
        }
        entry.1 += 1;
        inner.global.1 += 1;
        true
    }
}

/// TCP accept loop for the game port. Each connection must open with a
/// JOIN frame within a short deadline; afterwards the socket is driven by
/// a per-connection task multiplexing socket reads and lobby pushes.
pub async fn serve_game(listener: TcpListener, mgr: Arc<LobbyManager>) {
    loop {
        match listener.accept().await {
            Ok((mut stream, addr)) => {
                let Some(permit) = mgr.connection_limiter.try_acquire(addr.ip()) else {
                    let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "too many connections"}));
                    let _ = proto::write_frame(&mut stream, &reject).await;
                    continue;
                };
                let mgr = mgr.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let _ = connection_task(stream, mgr).await;
                });
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

/// Owns a seated player for the lifetime of its connection task. The game
/// socket loop can exit through several paths — clean EOF, protocol close,
/// or a write error while relaying lobby traffic — and every one of them
/// must remove the roster entry; otherwise the departed peer remains as a
/// permanent unsynchronized ghost that blocks READY/START.
struct JoinedSeat {
    lobby: Arc<Lobby>,
    slot: u8,
}

impl Drop for JoinedSeat {
    fn drop(&mut self) {
        self.lobby.leave(self.slot);
    }
}

async fn connection_task(stream: TcpStream, mgr: Arc<LobbyManager>) -> std::io::Result<()> {
    let peer_ip = stream.peer_addr().map(|addr| addr.ip()).unwrap_or(IpAddr::from([0, 0, 0, 0]));
    let (mut rd, mut wr) = stream.into_split();

    // Pre-join phase: browsing is useful, but it must not become a way to
    // hold sockets or harvest large live snapshots. The deadline is absolute
    // (list polling does not extend it), list responses use a compact summary,
    // and one connection may browse only a few times before joining/leaving.
    let prejoin_deadline = Instant::now() + Duration::from_secs(15);
    let mut lobby_list_requests = 0u8;
    let (join_req, join_payload): (JoinRequest, Vec<u8>) = loop {
        let remaining = prejoin_deadline.saturating_duration_since(Instant::now());
        let first = tokio::time::timeout(remaining, proto::read_frame(&mut rd)).await;
        let frame = match first {
            Ok(Ok(Some(frame))) => frame,
            Ok(Ok(None)) => {
                // Clean EOF — the browse probe disconnects after LOBBY_LIST
                // without joining; not an error worth a reject frame.
                crate::logging::log("connection closed before JOIN");
                return Ok(());
            }
            _ => {
                crate::logging::log("connection rejected: no JOIN before deadline");
                let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "no JOIN before deadline"}));
                let _ = proto::write_frame(&mut wr, &reject).await;
                return Ok(());
            }
        };
        match frame.ty {
            ty::LOBBY_LIST_REQ => {
                lobby_list_requests = lobby_list_requests.saturating_add(1);
                if lobby_list_requests > 4 {
                    let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "too many lobby list requests"}));
                    let _ = proto::write_frame(&mut wr, &reject).await;
                    return Ok(());
                }
                let mut lobbies = mgr.list_summary_json();
                lobbies.sort_by_key(|lobby_json| lobby_json["lobby_id"].as_u64().unwrap_or(0));
                let _ = proto::write_frame(&mut wr, &Frame::json(ty::LOBBY_LIST, &serde_json::json!({"lobbies": lobbies}))).await;
            }
            ty::JOIN => {
                let payload = frame.payload.clone();
                match frame.parse_json() {
                    Ok(req) => break (req, payload),
                    Err(err) => {
                        crate::logging::log(&format!("connection rejected: bad JOIN json: {err}"));
                        let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "bad JOIN"}));
                        let _ = proto::write_frame(&mut wr, &reject).await;
                        return Ok(());
                    }
                }
            }
            _ => {
                crate::logging::log("connection rejected: first frame was not JOIN");
                let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "first frame must be JOIN or LOBBY_LIST_REQ"}));
                let _ = proto::write_frame(&mut wr, &reject).await;
                return Ok(());
            }
        }
    };

    let Some(lobby) = mgr.get(join_req.lobby_id) else {
        crate::logging::log(&format!(
            "join rejected: player {:?} asked for unknown lobby #{}",
            join_req.player_name, join_req.lobby_id
        ));
        let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "no such lobby"}));
        let _ = proto::write_frame(&mut wr, &reject).await;
        return Ok(());
    };

    // Password-protected lobbies authenticate with a nonce-bound proof of
    // the salted verifier. The verifier hash never leaves the server, and the
    // proof commits to the exact JOIN serialization, so neither a passive
    // observer nor a replayed response can recover or reuse the password.
    let mut password_authenticated = false;
    if lobby.has_join_password() {
        let reason = if !join_req.password.is_empty() {
            Some("plaintext join passwords are not accepted".to_string())
        } else if !join_req
            .capabilities
            .iter()
            .any(|capability| capability == proto::CAPABILITY_JOIN_AUTH)
        {
            Some(format!(
                "client lacks the {} capability (update the game client)",
                proto::CAPABILITY_JOIN_AUTH
            ))
        } else if let Err(reason) = lobby.check_join_password_throttle(peer_ip) {
            Some(reason)
        } else {
            None
        };
        if let Some(reason) = reason {
            crate::logging::log(&format!(
                "join rejected: player {:?} → lobby {:?} (#{}): {reason}",
                join_req.player_name, lobby.name(), lobby.id
            ));
            let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": reason}));
            let _ = proto::write_frame(&mut wr, &reject).await;
            return Ok(());
        }

        let Some(challenge) = lobby.join_challenge(&join_payload) else {
            let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "join challenge unavailable"}));
            let _ = proto::write_frame(&mut wr, &reject).await;
            return Ok(());
        };
        proto::write_frame(&mut wr, &Frame::json(ty::JOIN_CHALLENGE, &challenge)).await?;
        let remaining = prejoin_deadline.saturating_duration_since(Instant::now());
        let auth_frame = match tokio::time::timeout(remaining, proto::read_frame(&mut rd)).await {
            Ok(Ok(Some(frame))) if frame.ty == ty::JOIN_AUTH => frame,
            Ok(Ok(Some(_))) => {
                let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "expected JOIN_AUTH"}));
                let _ = proto::write_frame(&mut wr, &reject).await;
                return Ok(());
            }
            _ => {
                let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "join authentication timed out"}));
                let _ = proto::write_frame(&mut wr, &reject).await;
                return Ok(());
            }
        };
        let auth = match auth_frame.parse_json::<proto::JoinAuth>() {
            Ok(auth) => auth,
            Err(_) => {
                let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "bad JOIN_AUTH"}));
                let _ = proto::write_frame(&mut wr, &reject).await;
                return Ok(());
            }
        };
        if !lobby.join_auth_ok(&challenge, &auth.response) {
            lobby.record_join_password_failure(peer_ip);
            crate::logging::log(&format!(
                "join rejected: player {:?} → lobby {:?} (#{}): bad join password",
                join_req.player_name, lobby.name(), lobby.id
            ));
            let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "bad join password"}));
            let _ = proto::write_frame(&mut wr, &reject).await;
            return Ok(());
        }
        lobby.record_join_password_success(peer_ip);
        password_authenticated = true;
    }

    let (tx, mut rx) = mpsc::channel::<Frame>(crate::lobby::PLAYER_QUEUE_CAP);
    let accept = match lobby.join(&join_req, tx, peer_ip, password_authenticated) {
        Ok(accept) => accept,
        Err(reason) => {
            crate::logging::log(&format!(
                "join rejected: player {:?} → lobby {:?} (#{}): {reason}",
                join_req.player_name, lobby.name(), lobby.id
            ));
            let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": reason}));
            let _ = proto::write_frame(&mut wr, &reject).await;
            return Ok(());
        }
    };
    let slot = accept.slot;
    let _seat = JoinedSeat { lobby: lobby.clone(), slot };
    proto::write_frame(&mut wr, &Frame::json(ty::JOIN_ACCEPT, &accept)).await?;

    // Mission sync: hash mismatch (or absent hash) ⇒ stream the bundle.
    // A non-MISSION_REQUEST frame is not consumed — it's forwarded into
    // the normal frame handler (e.g. a client that hashes first and
    // readies immediately).
    let lobby_clone = lobby.clone();
    let client_mission_sha = join_req.mission_sha256.to_ascii_lowercase();
    let server_mission_sha = lobby.mission_sha256.lock().unwrap().clone();
    if client_mission_sha != server_mission_sha {
        let first_after_join = tokio::time::timeout(Duration::from_secs(30), proto::read_frame(&mut rd)).await;
        match first_after_join {
            Ok(Ok(Some(f))) if f.ty == ty::MISSION_REQUEST => {
                if !lobby.note_mission_download(slot) {
                    let close = Frame::json(ty::CLOSE, &serde_json::json!({"message": "mission download rate limit exceeded"}));
                    let _ = proto::write_frame(&mut wr, &close).await;
                    return Ok(());
                }
                let bytes = lobby.mission_bytes.lock().unwrap().clone();
                for (chunk_index, chunk) in bytes.chunks(CHUNK).enumerate() {
                    let mut payload = Vec::with_capacity(4 + chunk.len());
                    payload.extend_from_slice(&((chunk_index * CHUNK) as u32).to_le_bytes());
                    payload.extend_from_slice(chunk);
                    proto::write_frame(&mut wr, &Frame { ty: ty::MISSION_CHUNK, payload }).await?;
                }
                let mut done_payload = Vec::with_capacity(36);
                done_payload.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                let sha = crate::security::sha256_hex(&bytes);
                done_payload.extend_from_slice(crate::hex::hex_decode(&sha).unwrap_or_default().as_slice());
                proto::write_frame(&mut wr, &Frame { ty: ty::MISSION_DONE, payload: done_payload }).await?;
            }
            Ok(Ok(Some(frame))) => {
                if !handle_client_frame(&lobby_clone, slot, &frame) {
                    return Ok(());
                }
            }
            Ok(Ok(None)) => return Ok(()),
            _ => {
                let close = Frame::json(ty::CLOSE, &serde_json::json!({"message": "mission synchronization request timed out"}));
                let _ = proto::write_frame(&mut wr, &close).await;
                return Ok(());
            }
        }
    }

    // Main loop: inbound socket frames vs. outbound lobby pushes. Joined
    // players may legitimately wait silently for a long time, so the idle
    // window is deliberately hours rather than seconds — its purpose is to
    // reclaim abandoned seats, not enforce gameplay activity.
    const JOINED_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
    let idle_timer = tokio::time::sleep(JOINED_IDLE_TIMEOUT);
    tokio::pin!(idle_timer);
    let lobby_clone = lobby.clone();
    loop {
        tokio::select! {
            inbound = proto::read_frame(&mut rd) => {
                let frame = match inbound {
                    Ok(Some(frame)) => frame,
                    _ => break,
                };
                idle_timer.as_mut().reset(tokio::time::Instant::now() + JOINED_IDLE_TIMEOUT);
                if !handle_client_frame(&lobby_clone, slot, &frame) {
                    break;
                }
            }
            outbound = rx.recv() => {
                match outbound {
                    Some(frame) => proto::write_frame(&mut wr, &frame).await?,
                    None => break,
                }
            }
            _ = &mut idle_timer => {
                let close = Frame::json(ty::CLOSE, &serde_json::json!({"message": "idle timeout"}));
                let _ = proto::write_frame(&mut wr, &close).await;
                break;
            }
        }
    }
    Ok(())
}

/// UDP receive loop for the low-latency input channel. Each datagram
/// carries exactly one framed message (`[u16 len][u8 type][payload]`). An
/// unknown source address must open with `UDP_BIND` (lobby id, slot, join
/// token); afterwards input and resync datagrams route to that lobby+slot.
/// Sequence validation inside epoch recovery handles loss and replay.
pub async fn serve_udp(socket: Arc<UdpSocket>, mgr: Arc<LobbyManager>) {
    let mut packet_buffer = vec![0u8; UDP_MAX_DATAGRAM];
    loop {
        let (datagram_len, peer_addr) = match socket.recv_from(&mut packet_buffer).await {
            Ok(received) => received,
            Err(_) => {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                continue;
            }
        };
        if datagram_len < 3 || !mgr.udp_rate_limiter.allow(peer_addr.ip()) {
            continue;
        }
        let payload_len = u16::from_le_bytes([packet_buffer[0], packet_buffer[1]]) as usize;
        // A datagram must contain its whole declared payload — anything
        // shorter is malformed, anything longer is ignored trailing.
        if payload_len > UDP_MAX_DATAGRAM || payload_len + 3 > datagram_len {
            continue;
        }
        let frame = Frame {
            ty: packet_buffer[2],
            payload: packet_buffer[3..3 + payload_len].to_vec(),
        };
        if frame.ty == ty::UDP_BIND {
            // u32 lobby_id | u8 slot | u64 token
            if frame.payload.len() == 13 {
                let lobby_id = u32::from_le_bytes(frame.payload[0..4].try_into().unwrap());
                let slot = frame.payload[4];
                let token = u64::from_le_bytes(frame.payload[5..13].try_into().unwrap());
                if let Some(lobby) = mgr.get(lobby_id) {
                    // Clients refresh UDP_BIND periodically — only log
                    // when the binding actually moves (first bind or a
                    // NAT address change), not every refresh.
                    let already_bound = lobby.udp_addr_is(slot, peer_addr);
                    if lobby.bind_udp(slot, token, peer_addr) {
                        mgr.udp_bindings.lock().unwrap().insert(peer_addr, (lobby_id, slot));
                        if !already_bound {
                            crate::logging::log(&format!(
                                "lobby {:?} (#{lobby_id}): UDP bound for slot {slot} from {peer_addr}",
                                lobby.name()
                            ));
                        }
                    }
                }
            }
            continue;
        }
        let Some((lobby_id, slot)) = mgr.udp_route(peer_addr) else {
            continue;
        };
        let Some(lobby) = mgr.get(lobby_id) else {
            mgr.udp_bindings.lock().unwrap().remove(&peer_addr);
            continue;
        };
        // Self-heal: the binding is only valid while that player holds
        // the slot and this exact address.
        if !lobby.udp_addr_is(slot, peer_addr) {
            mgr.udp_bindings.lock().unwrap().remove(&peer_addr);
            continue;
        }
        lobby.handle_udp_frame(slot, &frame);
    }
}

/// Returns `false` when the connection should close.
fn handle_client_frame(lobby: &Arc<Lobby>, slot: u8, frame: &Frame) -> bool {
    match frame.ty {
        ty::READY => {
            let requested = frame.payload.first().copied().unwrap_or(0) != 0;
            let outcome = {
                let mut players = lobby.players.lock().unwrap();
                let current_mission_sha = lobby.mission_sha256.lock().unwrap().clone();
                if let Some(player) = players[slot as usize].as_mut() {
                    // Ready is a claim about the exact mission bundle the
                    // lobby will launch. An unsynced peer may clear ready,
                    // but may never set it on stale or missing assets.
                    let accepted = !requested || player.mission_sha256 == current_mission_sha;
                    player.ready = requested && accepted;
                    Some((player.name.clone(), accepted))
                } else {
                    None
                }
            };
            if let Some((name, accepted)) = outcome {
                crate::logging::log(&format!(
                    "lobby {:?} (#{}): player {:?} {}ready{} (slot {slot})",
                    lobby.name(),
                    lobby.id,
                    name,
                    if requested { "" } else { "un" },
                    if accepted { "" } else { " rejected — mission not synchronized" }
                ));
            }
            lobby.broadcast_state();
            lobby.emit();
            // READY is status only — starting is always explicit
            // (START_REQUEST from a client, or the admin /start route).
            true
        }
        ty::MISSION_REQUEST => {
            lobby.send_mission_bundle(slot);
            true
        }
        ty::MISSION_ACK => {
            if let Ok(ack) = serde_json::from_slice::<proto::MissionAck>(&frame.payload) {
                lobby.note_mission_ack(slot, &ack.mission_sha256, ack.error);
            }
            true
        }
        ty::LOADOUT => {
            if let Ok(loadout) = serde_json::from_slice::<proto::LoadoutSelection>(&frame.payload) {
                if let Err(error) = lobby.set_loadout(slot, loadout) {
                    crate::logging::log(&format!(
                        "lobby {:?} (#{}): slot {slot} loadout rejected: {error}",
                        lobby.name(),
                        lobby.id
                    ));
                }
            }
            true
        }
        ty::AIRCRAFT => {
            if let Ok(selection) = serde_json::from_slice::<proto::AircraftSelection>(&frame.payload) {
                if let Err(error) = lobby.set_aircraft(slot, &selection.aircraft) {
                    crate::logging::log(&format!(
                        "lobby {:?} (#{}): slot {slot} aircraft rejected: {error}",
                        lobby.name(),
                        lobby.id
                    ));
                }
            }
            true
        }
        ty::RENAME => {
            if let Ok(rename) = serde_json::from_slice::<proto::PlayerRename>(&frame.payload) {
                if let Err(error) = lobby.rename_player(slot, &rename.name) {
                    crate::logging::log(&format!(
                        "lobby {:?} (#{}): slot {slot} rename rejected: {error}",
                        lobby.name(),
                        lobby.id
                    ));
                }
            }
            true
        }
        ty::START_REQUEST => {
            // The READY gate is unanimous: every joined player must be
            // ready (and the roster must reach min_players) before a
            // client request launches a waiting mission. A running mission
            // answers a reseated lane's request with a targeted in-progress START.
            if lobby.is_running() {
                let _ = lobby.send_rejoin_start(slot);
            } else if lobby.start_threshold_met() {
                let _ = lobby.start();
            }
            true
        }
        ty::INPUT => {
            lobby.handle_input(slot, &frame.payload);
            true
        }
        ty::BASELINE_ACK => {
            lobby.handle_baseline_ack(slot, &frame.payload);
            true
        }
        ty::RESYNC_REQ => {
            lobby.handle_resync_req(slot, &frame.payload);
            true
        }
        ty::CHAT => {
            let text = match lobby.accept_chat(slot, &frame.payload) {
                Ok(text) => text,
                Err(error) => {
                    crate::logging::log(&format!(
                        "lobby {:?} (#{}): slot {slot} chat rejected: {error}",
                        lobby.name(),
                        lobby.id
                    ));
                    return true;
                }
            };
            let name = lobby.players.lock().unwrap()[slot as usize]
                .as_ref()
                .map(|player| player.name.clone())
                .unwrap_or_default();
            crate::logging::log(&format!(
                "lobby {:?} (#{}): {:?} chat: {}",
                lobby.name(),
                lobby.id,
                name,
                text
            ));
            let mut payload = Vec::with_capacity(text.len() + 1);
            payload.push(slot);
            payload.extend_from_slice(text.as_bytes());
            lobby.broadcast(&Frame { ty: ty::CHAT, payload }, None);
            true
        }
        ty::EXIT => false,
        ty::MISSION_EXIT => {
            lobby.note_mission_exit(slot);
            true
        }
        _ => true,
    }
}
