//! Transport serving for lobbies: the TCP accept loop and per-connection
//! task (`serve_game`/`connection_task`/`handle_client_frame`), the UDP
//! datagram dispatch loop (`serve_udp`). Split from `lobby.rs`; everything
//! routes through `Lobby`'s public and crate-private methods unchanged.

use super::*;
use tokio::net::{TcpListener, TcpStream};

/// Datagrams larger than this are malformed — hot-path frames are tens
/// of bytes; the ceiling only guards the parse.
const UDP_MAX_DATAGRAM: usize = 2048;

/// TCP accept loop for the game port. Each connection must open with a
/// JOIN frame within a short deadline; afterwards the socket is driven by
/// a per-connection task multiplexing socket reads and lobby pushes.
pub async fn serve_game(listener: TcpListener, mgr: Arc<LobbyManager>) {
    loop {
        match listener.accept().await {
            Ok((stream, _addr)) => {
                let mgr = mgr.clone();
                tokio::spawn(async move {
                    let _ = connection_task(stream, mgr).await;
                });
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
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
    let (mut rd, mut wr) = stream.into_split();

    // Pre-join phase: the client may request the lobby list any number of
    // times before sending JOIN. Each LOBBY_LIST_REQ is answered with a
    // LOBBY_LIST snapshot; the first JOIN ends the phase. Idle deadline
    // keeps half-open connections from lingering.
    let join_req: JoinRequest = loop {
        let first = tokio::time::timeout(std::time::Duration::from_secs(15), proto::read_frame(&mut rd)).await;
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
                let mut lobbies = mgr.list_json();
                lobbies.sort_by_key(|lobby_json| lobby_json["lobby_id"].as_u64().unwrap_or(0));
                let _ = proto::write_frame(&mut wr, &Frame::json(ty::LOBBY_LIST, &serde_json::json!({"lobbies": lobbies}))).await;
            }
            ty::JOIN => match frame.parse_json() {
                Ok(req) => break req,
                Err(err) => {
                    crate::logging::log(&format!("connection rejected: bad JOIN json: {err}"));
                    let reject = Frame::json(ty::JOIN_REJECT, &serde_json::json!({"reason": "bad JOIN"}));
                    let _ = proto::write_frame(&mut wr, &reject).await;
                    return Ok(());
                }
            },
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

    let (tx, mut rx) = mpsc::channel::<Frame>(crate::lobby::PLAYER_QUEUE_CAP);
    let accept = match lobby.join(&join_req, tx) {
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
        match proto::read_frame(&mut rd).await? {
            Some(f) if f.ty == ty::MISSION_REQUEST => {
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
            Some(frame) => {
                if !handle_client_frame(&lobby_clone, slot, &frame) {
                    return Ok(());
                }
            }
            None => return Ok(()),
        }
    }

    // Main loop: inbound socket frames vs. outbound lobby pushes.
    let lobby_clone = lobby.clone();
    loop {
        tokio::select! {
            inbound = proto::read_frame(&mut rd) => {
                let frame = match inbound {
                    Ok(Some(frame)) => frame,
                    _ => break,
                };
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
        if datagram_len < 3 {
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
            let name = lobby.players.lock().unwrap()[slot as usize]
                .as_ref()
                .map(|player| player.name.clone())
                .unwrap_or_default();
            crate::logging::log(&format!(
                "lobby {:?} (#{}): {:?} chat: {}",
                lobby.name(),
                lobby.id,
                name,
                String::from_utf8_lossy(&frame.payload)
            ));
            let mut payload = Vec::with_capacity(frame.payload.len() + 1);
            payload.push(slot);
            payload.extend_from_slice(&frame.payload);
            lobby.broadcast(&Frame { ty: ty::CHAT, payload }, None);
            true
        }
        ty::EXIT => false,
        _ => true,
    }
}
