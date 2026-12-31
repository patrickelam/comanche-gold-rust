//! Lobby join, mission-bundle synchronization, and start negotiation.

use super::transport::{
    encode_frame, read_frame, ty, write_frame, Frame, NetImpairment, CONNECT_TIMEOUT, IO_TIMEOUT,
    MAX_FRAME, PROTO_VERSION,
};
use super::epoch::UdpInputFallback;
use super::{JoinAccept, NetClient, NetImpairmentConfig, RosterEntry, StartInfo, TransportDiagnostics};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::Read;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;
use web_time::Instant;

pub(super) fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Parse one tuning group object `{health, range, ammo, weapons[]}`.
/// Missing fields resolve to stock; present fields must be integers on the
/// bounded 25-step grid and weapon tokens must be known - anything else is
/// a hard error so a peer never silently simulates a different profile.
fn parse_tuning_group(
    json: &serde_json::Value,
    side: &str,
) -> Result<cg_core::sim::GroupTuning, String> {
    use cg_core::sim::{weapon_toggle, GroupTuning};
    let pct = |key: &str| -> Result<u16, String> {
        match json.get(key) {
            None | Some(serde_json::Value::Null) => Ok(100),
            Some(value) => {
                let number = value
                    .as_u64()
                    .ok_or_else(|| format!("tuning.{side}.{key} must be an integer"))?;
                u16::try_from(number).map_err(|_| format!("tuning.{side}.{key} out of range"))
            }
        }
    };
    let mut disabled_weapons = 0u8;
    match json.get("weapons") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                let token = item
                    .as_str()
                    .ok_or_else(|| format!("tuning.{side}.weapons entries must be strings"))?;
                let bit = weapon_toggle::bit_for_name(token)
                    .ok_or_else(|| format!("tuning.{side}.weapons unknown token {token:?}"))?;
                disabled_weapons |= bit;
            }
        }
        Some(_) => return Err(format!("tuning.{side}.weapons must be an array")),
    }
    let group = GroupTuning {
        health_percent: pct("health")?,
        range_percent: pct("range")?,
        ammo_percent: pct("ammo")?,
        disabled_weapons,
    };
    if !group.is_valid() {
        return Err(format!("tuning.{side} profile fails bounds validation"));
    }
    Ok(group)
}

/// Parse `modifiers.tuning` - absent/null is stock (`None`); a present
/// profile must fully validate or the START is rejected outright. Also
/// used by the waiting-lobby display for `LOBBY_STATE.gameplay_tuning`.
pub(crate) fn parse_gameplay_tuning(
    json: &serde_json::Value,
) -> Result<Option<cg_core::sim::GameplayTuning>, String> {
    use cg_core::sim::{GameplayTuning, TuningSide};
    if json.is_null() {
        return Ok(None);
    }
    if !json.is_object() {
        return Err("modifiers.tuning must be an object".to_string());
    }
    let mut tuning = GameplayTuning::stock();
    for side in TuningSide::ALL {
        let side_json = &json[side.name()];
        if side_json.is_null() {
            continue;
        }
        *tuning.group_mut(side) = parse_tuning_group(side_json, side.name())?;
    }
    match json.get("enemy_count") {
        None | Some(serde_json::Value::Null) => {}
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or_else(|| "tuning.enemy_count must be an integer".to_string())?;
            tuning.enemy_count_percent = u16::try_from(number)
                .map_err(|_| "tuning.enemy_count out of range".to_string())?;
        }
    }
    if !tuning.is_valid() {
        return Err("modifiers.tuning fails bounds validation".to_string());
    }
    Ok(Some(tuning))
}

pub(super) fn parse_modifiers(json: &serde_json::Value) -> Result<super::LobbyModifiers, String> {
    let f64_or = |key: &str, default: f64| json[key].as_f64().unwrap_or(default);
    Ok(super::LobbyModifiers {
        ammo_multiplier: f64_or("ammo_multiplier", 1.0),
        player_damage_scale: f64_or("player_damage_scale", 1.0),
        enemy_damage_scale: f64_or("enemy_damage_scale", 1.0),
        infinite_ammo: json["infinite_ammo"].as_bool().unwrap_or(false),
        invulnerable_players: json["invulnerable_players"].as_bool().unwrap_or(false),
        weather_override: json["weather_override"].as_i64().map(|value| value as i32),
        death_policy: json["death_policy"]
            .as_str()
            .unwrap_or("manual_respawn")
            .to_string(),
        custom_flags: json["custom_flags"]
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        gameplay_tuning: parse_gameplay_tuning(&json["tuning"])?,
    })
}

fn parse_loadout_stores(value: &serde_json::Value) -> Option<cg_mission::LoadoutStores> {
    if value.is_null() {
        return None;
    }
    Some(cg_mission::LoadoutStores {
        rockets: u8::try_from(value["rockets"].as_u64()?).ok()?,
        stingers: u8::try_from(value["stingers"].as_u64()?).ok()?,
        hellfires: u8::try_from(value["hellfires"].as_u64()?).ok()?,
        show_efams: value["show_efams"].as_bool().unwrap_or(false),
    })
}

pub(crate) fn parse_roster(value: &serde_json::Value) -> Vec<RosterEntry> {
    value
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| RosterEntry {
                    slot: row["slot"].as_u64().unwrap_or(0) as u8,
                    name: row["name"].as_str().unwrap_or_default().to_string(),
                    ready: row["ready"].as_bool().unwrap_or(false),
                    mission_synced: row["mission_synced"].as_bool().unwrap_or(false),
                    mission_sync_error: row["mission_sync_error"].as_str().map(str::to_string),
                    loadout: parse_loadout_stores(&row["loadout"]),
                    aircraft: row["aircraft"].as_str().map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row of the pre-join lobby listing (`LOBBY_LIST` reply), distilled
/// from the server's lobby snapshot for menu display.
#[derive(Debug, Clone)]
pub struct LobbySummary {
    pub id: u32,
    pub name: String,
    pub mode: String,
    pub state: String,
    pub players: usize,
    pub max_players: u32,
    pub has_password: bool,
    pub mission_ref: String,
}

/// Default cg-server game port - applied when the user supplies a bare
/// host or DNS name with no `:port` suffix.
const DEFAULT_SERVER_PORT: u16 = 7777;
const JOIN_AUTH_SCHEME: &str = "cg-join-auth-v1";
const CAPABILITY_JOIN_AUTH: &str = "join_auth";

/// Resolve a user-supplied server address to one socket address. Accepts
/// `host:port`, bare IPv4/IPv6 literals, bracketed IPv6, and DNS names;
/// a missing port defaults to [`DEFAULT_SERVER_PORT`].
pub(super) fn resolve_server_addr(addr: &str) -> Result<SocketAddr, String> {
    let addr = addr.trim();
    // Empty input would otherwise degrade to ":7777" → the wildcard
    // address; reject it up front.
    if addr.is_empty() {
        return Err("resolve : empty server address".to_string());
    }
    if let Ok(ip) = addr.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_SERVER_PORT));
    }
    match addr.to_socket_addrs() {
        Ok(mut addrs) => addrs
            .next()
            .ok_or_else(|| format!("resolve {addr}: no addresses")),
        Err(first) => {
            // No port suffix - retry with the default game port. DNS
            // names reach this branch too: `to_socket_addrs` on a bare
            // hostname fails before any lookup happens.
            let with_port = format!("{addr}:{DEFAULT_SERVER_PORT}");
            with_port
                .to_socket_addrs()
                .map_err(|_| format!("resolve {addr}: {first}"))?
                .next()
                .ok_or_else(|| format!("resolve {addr}: no addresses"))
        }
    }
}

/// Browse-phase helper: connect, ask for the lobby list, disconnect. The
/// helper itself blocks, so the interactive menu runs it on a worker; reads
/// use a short stall deadline - a server that never answers LOBBY_LIST_REQ
/// (pre-protocol build) gets a JOIN_REJECT instead and surfaces as an error.
pub fn list_lobbies(addr: &str) -> Result<Vec<LobbySummary>, String> {
    let socket_addr = resolve_server_addr(addr)?;
    let mut stream = TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT)
        .map_err(|error| format!("connect {addr}: {error}"))?;
    stream.set_nodelay(true).ok();
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
    write_frame(
        &mut stream,
        &Frame {
            ty: ty::LOBBY_LIST_REQ,
            payload: Vec::new(),
        },
    )?;
    loop {
        let frame = read_frame(&mut stream)?
            .ok_or_else(|| "server closed during lobby list".to_string())?;
        match frame.ty {
            ty::LOBBY_LIST => {
                let json: serde_json::Value = serde_json::from_slice(&frame.payload)
                    .map_err(|error| format!("LOBBY_LIST json: {error}"))?;
                let lobbies = json["lobbies"]
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|lobby| LobbySummary {
                                id: lobby["lobby_id"].as_u64().unwrap_or(0) as u32,
                                name: lobby["name"].as_str().unwrap_or_default().to_string(),
                                mode: lobby["mode"].as_str().unwrap_or_default().to_string(),
                                state: lobby["state"].as_str().unwrap_or_default().to_string(),
                                players: lobby["roster"].as_array().map_or(0, |roster| roster.len()),
                                max_players: lobby["max_players"].as_u64().unwrap_or(0) as u32,
                                has_password: lobby["password"].as_bool().unwrap_or(false),
                                mission_ref: lobby["mission_ref"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                return Ok(lobbies);
            }
            ty::JOIN_REJECT => {
                let json: serde_json::Value =
                    serde_json::from_slice(&frame.payload).unwrap_or_default();
                return Err(format!(
                    "lobby list rejected: {}",
                    json["reason"].as_str().unwrap_or("unknown")
                ));
            }
            ty::CLOSE => {
                let json: serde_json::Value =
                    serde_json::from_slice(&frame.payload).unwrap_or_default();
                return Err(format!(
                    "server closed: {}",
                    json["message"].as_str().unwrap_or("unknown")
                ));
            }
            _ => continue,
        }
    }
}

/// One in-flight mission-bundle transfer. Only one transfer may be active
/// per connection: chunk frames carry no transfer generation, so overlapping
/// requests would be ambiguous if an admin swapped the mission mid-download.
pub(super) struct MissionDownload {
    pub(super) bytes: Vec<u8>,
    /// Integrity failure noticed while chunks are arriving. The transfer is
    /// still drained through DONE so the socket stays frame-aligned.
    pub(super) error: Option<String>,
}

/// STORED-method zip reader for the downloaded mission bundle. Only what the
/// server's `store_zip` writer emits is supported: data-descriptor-free local
/// file headers with method 0.
pub fn extract_stored_zip(bundle: &[u8], dir: &std::path::Path) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("mkdir {}: {error}", dir.display()))?;
    let entries = cg_asset::stored_zip::parse(bundle).map_err(|error| error.to_string())?;
    for entry in &entries {
        // Mission bundle names are flat filenames written by the server;
        // reject anything that could escape the landing directory.
        if entry.name.is_empty()
            || entry.name.contains('/')
            || entry.name.contains('\\')
            || entry.name.contains("..")
        {
            return Err(format!("unsafe zip entry name {:?}", entry.name));
        }
    }

    let mut written = Vec::with_capacity(entries.len());
    for entry in entries {
        std::fs::write(dir.join(entry.name), entry.data)
            .map_err(|error| format!("write {}: {error}", entry.name))?;
        written.push(entry.name.to_string());
    }
    Ok(written)
}

/// Discover a mission stem from extracted bundle files (`<STEM>.MIS`).
pub fn bundle_mission_stem(names: &[String]) -> Option<String> {
    names
        .iter()
        .find(|name| name.to_ascii_lowercase().ends_with(".mis"))
        .map(|name| name[..name.len() - 4].to_string())
}

impl NetClient {
    /// Connect, JOIN, and perform mission sync. `mission_sha256` empty means
    /// "serve me the bundle": after JOIN_ACCEPT the client immediately
    /// requests the zip and collects MISSION_CHUNK/MISSION_DONE.
    #[cfg(test)]
    pub fn connect(
        addr: &str,
        lobby_id: u32,
        player_name: &str,
        password: &str,
    ) -> Result<NetClient, String> {
        Self::connect_with_impairment(
            addr,
            lobby_id,
            player_name,
            password,
            NetImpairmentConfig::default(),
        )
    }

    /// Connect with an explicit debug network-impairment profile. The
    /// profile is caller-supplied so transport behavior is visible at the
    /// process invocation rather than implicitly environment-dependent.
    pub fn connect_with_impairment(
        addr: &str,
        lobby_id: u32,
        player_name: &str,
        password: &str,
        impairment_config: NetImpairmentConfig,
    ) -> Result<NetClient, String> {
        let socket_addr = resolve_server_addr(addr)?;
        let mut stream = TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT)
            .map_err(|error| format!("connect {addr}: {error}"))?;
        stream.set_nodelay(true).ok();
        stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
        stream.set_write_timeout(Some(IO_TIMEOUT)).ok();
        let join_value = json!({
            "version": PROTO_VERSION,
            "lobby_id": lobby_id,
            "player_name": player_name,
            // Passwords are never sent in JOIN. A protected lobby answers
            // with JOIN_CHALLENGE and the password is used only in the
            // local nonce-bound proof below.
            "password": "",
            "mission_sha256": "",
            // Capabilities this build understands. `mission_sync`
            // is mandatory for every lobby; the optional gameplay
            // tokens admit this client to lobbies whose START-locked
            // enhancements require them.
            "capabilities": ["enhanced_rockets", "enhanced_cannon", "enhanced_hellfires", "gameplay_tuning", "mission_sync", "loadout_selection", "aircraft_selection", cg_netproto::CAPABILITY_MULTIPLAYER, CAPABILITY_JOIN_AUTH],
            "modern_codec_version": cg_netproto::CODEC_VERSION,
        });
        let join_frame = Frame::json(ty::JOIN, join_value);
        let join_sha256 = sha256_hex(&join_frame.payload);
        write_frame(&mut stream, &join_frame)?;
        let mut first =
            read_frame(&mut stream)?.ok_or_else(|| "server closed during join".to_string())?;
        if first.ty == ty::JOIN_CHALLENGE {
            let challenge: serde_json::Value = serde_json::from_slice(&first.payload)
                .map_err(|error| format!("JOIN_CHALLENGE json: {error}"))?;
            if challenge["scheme"].as_str() != Some(JOIN_AUTH_SCHEME) {
                return Err(format!(
                    "join rejected: unsupported password authentication scheme {:?}",
                    challenge["scheme"].as_str().unwrap_or_default()
                ));
            }
            if challenge["join_sha256"].as_str() != Some(join_sha256.as_str()) {
                return Err("join rejected: password challenge does not match JOIN transcript".to_string());
            }
            let salt = challenge["password_salt"].as_str().unwrap_or_default();
            let nonce = challenge["nonce"].as_str().unwrap_or_default();
            let password_hash = sha256_hex(format!("{salt}{password}").as_bytes());
            let proof_input = format!("{JOIN_AUTH_SCHEME}|{nonce}|{join_sha256}|{password_hash}");
            let response = sha256_hex(proof_input.as_bytes());
            write_frame(
                &mut stream,
                &Frame::json(ty::JOIN_AUTH, json!({"response": response})),
            )?;
            first = read_frame(&mut stream)?
                .ok_or_else(|| "server closed during join authentication".to_string())?;
        }
        let accept: JoinAccept = match first.ty {
            ty::JOIN_ACCEPT => {
                let json: serde_json::Value = serde_json::from_slice(&first.payload)
                    .map_err(|error| format!("JOIN_ACCEPT json: {error}"))?;
                let sync_mode = json["sync_mode"].as_str().unwrap_or_default();
                if sync_mode != "modern" {
                    return Err(format!(
                        "join rejected: server uses unsupported sync mode {sync_mode:?}; only the \"modern\" sync mode is supported"
                    ));
                }
                let server_codec = json["modern_codec_version"].as_u64().unwrap_or(0);
                if server_codec != u64::from(cg_netproto::CODEC_VERSION) {
                    return Err(format!(
                        "join rejected: server codec version {server_codec} incompatible (client speaks {})",
                        cg_netproto::CODEC_VERSION
                    ));
                }
                JoinAccept {
                    slot: json["slot"].as_u64().unwrap_or(0) as u8,
                    lobby_id: json["lobby_id"].as_u64().unwrap_or(0) as u32,
                    lobby_name: json["lobby_name"].as_str().unwrap_or_default().to_string(),
                    mode: json["mode"].as_str().unwrap_or_default().to_string(),
                    min_players: json["min_players"].as_u64().unwrap_or(1) as u8,
                    mission_ref: json["mission_ref"].as_str().unwrap_or_default().to_string(),
                    mission_sha256: json["mission_sha256"].as_str().unwrap_or_default().to_string(),
                    roster: parse_roster(&json["roster"]),
                    death_policy: json["modifiers"]["death_policy"]
                        .as_str()
                        .unwrap_or("manual_respawn")
                        .to_string(),
                    allow_enhanced_render_distance: json["allow_enhanced_render_distance"]
                        .as_bool()
                        .unwrap_or(false),
                    allow_aircraft_selection: json["allow_aircraft_selection"]
                        .as_bool()
                        .unwrap_or(false),
                    udp_port: json["udp_port"].as_u64().map(|port| port as u16),
                    udp_token: json["udp_token"].as_u64(),
                }
            }
            ty::JOIN_REJECT => {
                let json: serde_json::Value =
                    serde_json::from_slice(&first.payload).unwrap_or_default();
                return Err(format!(
                    "join rejected: {}",
                    json["reason"].as_str().unwrap_or("unknown")
                ));
            }
            other => {
                return Err(format!(
                    "expected JOIN_ACCEPT, got frame type 0x{other:02x}"
                ))
            }
        };
        let mut client = NetClient {
            stream,
            udp: None,
            accept,
            mission_bundle: None,
            verified_mission_sha256: String::new(),
            mission_download: None,
            mission_sync_error: None,
            server_mission_ack_sha256: String::new(),
            mission_sync_version: 0,
            baseline_reassembler: cg_netproto::BaselineReassembler::default(),
            baseline_payloads: VecDeque::new(),
            baseline_decoder: None,
            baselines: VecDeque::new(),
            udp_raw: VecDeque::new(),
            deltas: VecDeque::new(),
            input_ack: None,
            udp_input_fallback: UdpInputFallback::default(),
            impairment: NetImpairment::from_config(impairment_config),
            udp_tx_delay: VecDeque::new(),
            udp_rx_delay: VecDeque::new(),
            transport_diagnostics: TransportDiagnostics::default(),
            udp_bind_refresh: None,
            backlog: VecDeque::new(),
            events: Vec::new(),
            eof: false,
        };
        if client.impairment.active() {
            eprintln!(
                "net impairment enabled: delay={}ms jitter={}ms loss={}% (command-line flags)",
                client.impairment.delay.as_millis(),
                client.impairment.jitter.as_millis(),
                client.impairment.loss_pct
            );
        }
        // UDP data channel: when the server advertised a port, bind an
        // ephemeral socket and open with UDP_BIND so the server can
        // attribute this address to our slot. Any failure leaves the
        // session on TCP - the protocol is transport-agnostic.
        if let (Some(port), Some(token)) = (client.accept.udp_port, client.accept.udp_token) {
            let bind_addr = if socket_addr.is_ipv6() {
                "[::]:0"
            } else {
                "0.0.0.0:0"
            };
            // The socket receive buffer must absorb full world-update bursts:
            // action-scene batches fragment into a score of datagrams emitted
            // back-to-back inside one server tick, while this client drains
            // the socket once per presented frame. The OS default (64 KiB on
            // Windows) holds barely two such bursts, so any frame hitch
            // overflows it and the client loses fragments on a perfectly
            // clean link - indistinguishable downstream from real network
            // loss. Four megabytes turns burst absorption into a non-issue.
            #[cfg(not(target_arch = "wasm32"))]
            let udp_bind = |bind_addr: &str| -> Option<UdpSocket> {
                let parsed: SocketAddr = bind_addr.parse().ok()?;
                let domain = if parsed.is_ipv6() {
                    socket2::Domain::IPV6
                } else {
                    socket2::Domain::IPV4
                };
                let socket = socket2::Socket::new(domain, socket2::Type::DGRAM, Some(socket2::Protocol::UDP)).ok()?;
                socket.set_recv_buffer_size(4 * 1024 * 1024).ok();
                socket.set_send_buffer_size(1024 * 1024).ok();
                socket.bind(&parsed.into()).ok()?;
                let std_sock: UdpSocket = socket.into();
                std_sock.set_nonblocking(true).ok();
                Some(std_sock)
            };
            // Browsers have no UDP sockets: browser builds never bind, which
            // the protocol already tolerates as the TCP-fallback session
            // shape. Multiplayer is compiled out of the browser menu in v1,
            // so this path is inert there regardless.
            #[cfg(target_arch = "wasm32")]
            let udp_bind = |_: &str| -> Option<UdpSocket> { None };
            if let Some(sock) = udp_bind(bind_addr) {
                let target = SocketAddr::new(socket_addr.ip(), port);
                let mut payload = Vec::with_capacity(13);
                payload.extend_from_slice(&client.accept.lobby_id.to_le_bytes());
                payload.push(client.accept.slot);
                payload.extend_from_slice(&token.to_le_bytes());
                let bytes = encode_frame(&Frame {
                    ty: ty::UDP_BIND,
                    payload,
                });
                let _ = sock.send_to(&bytes, target);
                client.udp = Some((sock, target));
                client.udp_bind_refresh = Some((bytes, target, Instant::now()));
            }
        }
        // The offered hash is empty, so initial synchronization always
        // downloads the server's servable bundle. The transfer machinery is
        // the same mid-connection path used after admin mission swaps;
        // interleaved lobby traffic remains frame-aligned through dispatch.
        client.request_mission_download()?;
        while client.mission_download_active() {
            let frame = read_frame(&mut client.stream)?
                .ok_or_else(|| "server closed during mission sync".to_string())?;
            client.dispatch(frame.ty, frame.payload);
        }
        if let Some(error) = client.mission_sync_error() {
            return Err(format!("mission sync failed: {error}"));
        }
        Ok(client)
    }

    pub fn slot(&self) -> u8 {
        self.accept.slot
    }

    /// Whether a mission-bundle transfer is currently being drained.
    pub fn mission_download_active(&self) -> bool {
        self.mission_download.is_some()
    }

    /// Latest local mission transfer/verification failure, if any.
    pub fn mission_sync_error(&self) -> Option<&str> {
        self.mission_sync_error.as_deref()
    }

    /// Whether the client holds verified bytes for the mission hash the
    /// lobby currently advertises. This is asset truth; the separate
    /// server-side acknowledgement is transmitted automatically.
    pub fn mission_assets_synced(&self) -> bool {
        !self.verified_mission_sha256.is_empty()
            && self
                .verified_mission_sha256
                .eq_ignore_ascii_case(&self.accept.mission_sha256)
    }

    /// Successful verified-bundle generation; changes when a new bundle
    /// replaces the previously verified bytes.
    pub fn mission_sync_version(&self) -> u64 {
        self.mission_sync_version
    }

    /// Hash of the verified mission bundle currently held locally.
    #[cfg(test)]
    pub fn verified_mission_sha256(&self) -> &str {
        &self.verified_mission_sha256
    }

    /// Ask the server for its current mission bundle unless one transfer
    /// is already in flight. Overlapping transfers are deliberately not
    /// representable: chunk frames carry offsets but no transfer id.
    fn request_mission_download(&mut self) -> Result<(), String> {
        if self.mission_download.is_some() {
            return Ok(());
        }
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::MISSION_REQUEST,
                payload: Vec::new(),
            },
        )?;
        self.mission_sync_error = None;
        self.mission_download = Some(MissionDownload {
            bytes: Vec::new(),
            error: None,
        });
        Ok(())
    }

    /// Non-fallible variant for frame dispatch: a write failure is itself
    /// the visible synchronization failure and subsequent socket use will
    /// surface the dead connection.
    fn begin_mission_download(&mut self) {
        if let Err(error) = self.request_mission_download() {
            self.mission_sync_error = Some(format!("mission request write: {error}"));
        }
    }

    /// Send the terminal per-transfer acknowledgement. Successful hashes
    /// are remembered so a later lobby snapshot does not cause an
    /// ACK/LOBBY_STATE echo loop; failure acknowledgements are not cached
    /// because they never authorize launch.
    fn send_mission_ack(&mut self, mission_sha256: &str, error: Option<&str>) {
        let payload = match error {
            Some(error) => json!({"mission_sha256": mission_sha256, "error": error}),
            None => json!({"mission_sha256": mission_sha256}),
        };
        if write_frame(&mut self.stream, &Frame::json(ty::MISSION_ACK, payload)).is_ok()
            && error.is_none()
        {
            self.server_mission_ack_sha256 = mission_sha256.to_ascii_lowercase();
        }
    }

    /// Apply the live lobby identity carried by LOBBY_STATE. Rename and
    /// mission edits are pushed here without disconnecting the client.
    /// A hash the client does not possess starts exactly one transfer;
    /// a hash it already possesses is re-acknowledged once because the
    /// server invalidates per-player sync on every hash change.
    pub(super) fn note_lobby_state(&mut self, snapshot: &serde_json::Value) {
        if let Some(name) = snapshot["name"].as_str() {
            self.accept.lobby_name = name.to_string();
        }
        if let Some(mission_ref) = snapshot["mission_ref"].as_str() {
            self.accept.mission_ref = mission_ref.to_string();
        }
        if let Some(death_policy) = snapshot["death_policy"].as_str() {
            self.accept.death_policy = death_policy.to_string();
        }
        let previous_sha = self.accept.mission_sha256.clone();
        if let Some(sha) = snapshot["mission_sha256"].as_str() {
            let sha = sha.to_ascii_lowercase();
            if sha != previous_sha {
                self.accept.mission_sha256 = sha.clone();
                self.mission_sync_error = None;
                if self.server_mission_ack_sha256 != sha {
                    self.server_mission_ack_sha256.clear();
                }
            }
        }
        if snapshot["state"].as_str() != Some("waiting") {
            return;
        }
        let current_sha = self.accept.mission_sha256.clone();
        if current_sha.is_empty() {
            return;
        }
        // The server invalidates its per-player ack on every hash transition,
        // including a transition back to bytes this client already verified.
        // Roster truth is therefore part of the re-ack decision: the local
        // `server_mission_ack_sha256` cache alone cannot distinguish "still
        // acknowledged" from "same hash, but acknowledgement was cleared".
        let own_mission_synced = snapshot["roster"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row["slot"].as_u64() == Some(u64::from(self.accept.slot)))
                    .map(|row| row["mission_synced"].as_bool())
            })
            .flatten();
        if self
            .verified_mission_sha256
            .eq_ignore_ascii_case(&current_sha)
        {
            if own_mission_synced == Some(false)
                || self.server_mission_ack_sha256 != current_sha.to_ascii_lowercase()
            {
                let ack_sha = self.verified_mission_sha256.clone();
                self.send_mission_ack(&ack_sha, None);
            }
        } else {
            self.begin_mission_download();
        }
    }

    pub(super) fn handle_mission_chunk(&mut self, payload: &[u8]) {
        let Some(mut download) = self.mission_download.take() else {
            return;
        };
        if download.error.is_none() {
            if payload.len() < 4 {
                download.error = Some("short MISSION_CHUNK".to_string());
            } else {
                let offset = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
                if offset != download.bytes.len() {
                    download.error = Some(format!(
                        "mission bundle chunk out of order: offset {offset}, expected {}",
                        download.bytes.len()
                    ));
                } else {
                    download.bytes.extend_from_slice(&payload[4..]);
                }
            }
        }
        self.mission_download = Some(download);
    }

    /// Terminate one transfer. Bytes become the active mission bundle only
    /// after the declared size and SHA-256 both verify; every failure keeps
    /// the previous verified bundle untouched and is reported both locally
    /// and to the server roster.
    pub(super) fn handle_mission_done(&mut self, payload: &[u8]) {
        let Some(download) = self.mission_download.take() else {
            return;
        };
        let actual_sha = sha256_hex(&download.bytes);
        let mut error = download.error;
        if payload.len() < 36 {
            if error.is_none() {
                error = Some("short MISSION_DONE".to_string());
            }
        } else {
            let size = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
            let expected_sha: String = payload[4..36]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            if error.is_none() && size != download.bytes.len() {
                error = Some(format!(
                    "mission bundle truncated: {} of {size} bytes",
                    download.bytes.len()
                ));
            }
            if error.is_none() && !actual_sha.eq_ignore_ascii_case(&expected_sha) {
                error = Some("mission bundle sha256 mismatch".to_string());
            }
        }

        if let Some(error) = error {
            self.mission_sync_error = Some(error.clone());
            self.send_mission_ack(&actual_sha, Some(&error));
            return;
        }
        // The admin may have swapped the mission again while this transfer
        // was in flight. Such bytes are honestly acknowledged but are not
        // installed or exposed to the asset cache: they are already stale
        // relative to the lobby's current hash. Only now - after the old
        // stream reached DONE - is a follow-up request unambiguous on the
        // chunk wire format.
        let current_sha = self.accept.mission_sha256.clone();
        if !current_sha.is_empty() && !actual_sha.eq_ignore_ascii_case(&current_sha) {
            self.send_mission_ack(&actual_sha, None);
            if !self
                .verified_mission_sha256
                .eq_ignore_ascii_case(&current_sha)
            {
                self.begin_mission_download();
            }
            return;
        }

        self.mission_bundle = Some(download.bytes);
        self.verified_mission_sha256 = actual_sha.clone();
        self.mission_sync_error = None;
        self.mission_sync_version = self.mission_sync_version.wrapping_add(1);
        self.send_mission_ack(&actual_sha, None);
    }

    pub fn set_ready(&mut self, ready: bool) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::READY,
                payload: vec![u8::from(ready)],
            },
        )
    }

    /// Publish this player's preflight stores for the lobby roster. The
    /// server mirrors the selection back in LOBBY_STATE and locks it into
    /// the next START roster.
    pub fn send_loadout(&mut self, stores: cg_mission::LoadoutStores) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame::json(
                ty::LOADOUT,
                serde_json::json!({
                    "rockets": stores.rockets,
                    "stingers": stores.stingers,
                    "hellfires": stores.hellfires,
                    "show_efams": stores.show_efams,
                }),
            ),
        )
    }

    /// Publish this player's aircraft selection for the lobby roster. The
    /// server validates the id against the embedded shared roster, mirrors
    /// the selection back in LOBBY_STATE, and locks it into the next
    /// START roster. Selections are rejected server-side unless the lobby
    /// allows aircraft selection.
    pub fn send_aircraft(&mut self, aircraft: &str) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame::json(
                ty::AIRCRAFT,
                serde_json::json!({"aircraft": aircraft}),
            ),
        )
    }

    /// Publish a waiting-lobby display-name edit. The server mirrors it
    /// back through the next LOBBY_STATE roster snapshot.
    pub fn set_player_name(&mut self, name: &str) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame::json(ty::RENAME, serde_json::json!({"name": name})),
        )
    }

    pub fn request_start(&mut self) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::START_REQUEST,
                payload: Vec::new(),
            },
        )
    }

    /// Poll the socket for START without committing to a blocking read.
    /// Peeks whole frames before consuming so the stream never sits
    /// mid-frame across calls; returns `Ok(None)` when the budget elapses
    /// without START. Used by the interactive lobby screen.
    pub fn poll_start(&mut self, budget: Duration) -> Result<Option<StartInfo>, String> {
        const POLL_SLICE: Duration = Duration::from_millis(10);
        let deadline = Instant::now() + budget;
        // A zero budget is the interactive menu path: it must inspect bytes
        // that are already present without sleeping out even one read-timeout
        // slice. Positive budgets retain the short timeout loop used by the
        // headless launcher and protocol tests.
        let nonblocking = budget.is_zero();
        if nonblocking {
            self.stream
                .set_nonblocking(true)
                .map_err(|error| format!("socket nonblocking: {error}"))?;
        } else {
            self.stream.set_read_timeout(Some(POLL_SLICE)).ok();
        }
        let result = self.poll_start_inner(deadline, nonblocking);
        if nonblocking {
            self.stream.set_nonblocking(false).ok();
        }
        self.stream.set_read_timeout(Some(IO_TIMEOUT)).ok();
        result
    }

    fn poll_start_inner(&mut self, deadline: Instant, bounded: bool) -> Result<Option<StartInfo>, String> {
        // Interactive menu quanta drain a bounded slice of already-available
        // work. Without this cap a flooded mission-chunk stream is technically
        // nonblocking yet can keep the lobby thread copying frames for many
        // milliseconds in one presented frame. Positive-budget callers retain
        // the old deadline-driven behavior for headless launches/tests.
        const ZERO_BUDGET_FRAME_LIMIT: usize = 8;
        const ZERO_BUDGET_BYTE_LIMIT: usize = 64 * 1024;
        let mut drained_frames = 0usize;
        let mut drained_bytes = 0usize;
        loop {
            if bounded
                && (drained_frames >= ZERO_BUDGET_FRAME_LIMIT
                    || drained_bytes >= ZERO_BUDGET_BYTE_LIMIT)
            {
                return Ok(None);
            }
            // Service the UDP channel while waiting for START: resends a
            // lost UDP_BIND and drains any early control datagrams.
            self.drain_udp();
            if let Some(frame) = self.backlog.pop_front() {
                drained_frames += 1;
                drained_bytes += frame.payload.len();
                if let Some(info) = self.handle_start_phase(frame)? {
                    return Ok(Some(info));
                }
                continue;
            }
            if self.eof {
                return Err("server closed before START".to_string());
            }
            // Peek the header then the whole frame: the socket only yields
            // complete frames, so a partial read can never strand the
            // stream mid-frame between menu ticks. Each `peek` blocks up to
            // the short poll timeout, which is the pacing for this loop.
            let mut hdr = [0u8; 3];
            match self.stream.peek(&mut hdr) {
                Ok(0) => {
                    self.eof = true;
                    return Err("server closed before START".to_string());
                }
                Ok(available) if available < hdr.len() => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    continue;
                }
                Ok(_) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    continue;
                }
                Err(error) => return Err(format!("socket peek: {error}")),
            }
            let payload_len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
            if payload_len > MAX_FRAME {
                return Err("frame too large".to_string());
            }
            let mut bytes = vec![0u8; 3 + payload_len];
            match self.stream.peek(&mut bytes) {
                Ok(available) if available < bytes.len() => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    continue;
                }
                Ok(_) => {}
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        || error.kind() == std::io::ErrorKind::TimedOut =>
                {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    continue;
                }
                Err(error) => return Err(format!("socket peek: {error}")),
            }
            self.stream
                .read_exact(&mut bytes)
                .map_err(|error| format!("socket read: {error}"))?;
            let frame = Frame {
                ty: bytes[2],
                payload: bytes[3..].to_vec(),
            };
            drained_frames += 1;
            drained_bytes += frame.payload.len();
            if let Some(info) = self.handle_start_phase(frame)? {
                return Ok(Some(info));
            }
        }
    }

    /// Clear epoch-scoped state so a START on a reused connection
    /// begins with no stale world updates, acknowledgement frontiers, or
    /// lifecycle events from the previous mission.
    pub(super) fn reset_epoch_state(&mut self) {
        self.baseline_reassembler = cg_netproto::BaselineReassembler::default();
        self.baseline_payloads.clear();
        self.baseline_decoder = None;
        self.baselines.clear();
        self.udp_raw.clear();
        self.deltas.clear();
        self.input_ack = None;
        self.udp_input_fallback.reset_epoch();
        self.udp_tx_delay.clear();
        self.udp_rx_delay.clear();
        self.transport_diagnostics = TransportDiagnostics::default();
        self.events.clear();
    }

    pub(super) fn handle_start_phase(&mut self, frame: Frame) -> Result<Option<StartInfo>, String> {
        if frame.ty == ty::START {
            self.reset_epoch_state();
            let json: serde_json::Value =
                serde_json::from_slice(&frame.payload).map_err(|error| format!("START json: {error}"))?;
            let start_mission_sha256 = json["mission_sha256"].as_str().unwrap_or_default().to_string();
            // Defense in depth beneath the server's launch gate: the only
            // mission this peer may enter is the exact verified byte bundle
            // it acknowledged. Never fall back to older cached assets when
            // a force-start or foreign server races the sync transfer.
            if !start_mission_sha256.is_empty()
                && !self
                    .verified_mission_sha256
                    .eq_ignore_ascii_case(&start_mission_sha256)
            {
                return Err(format!(
                    "START names mission sha256 {start_mission_sha256}, but the verified local bundle is {}",
                    if self.verified_mission_sha256.is_empty() {
                        "missing".to_string()
                    } else {
                        self.verified_mission_sha256.clone()
                    }
                ));
            }
            let sync_mode = json["sync_mode"].as_str().unwrap_or_default();
            if sync_mode != "modern" {
                return Err(format!(
                    "START uses unsupported sync mode {sync_mode:?}; only the \"modern\" sync mode is supported"
                ));
            }
            return Ok(Some(StartInfo {
                epoch: json["epoch"].as_u64().unwrap_or(0) as u32,
                mission_sha256: start_mission_sha256,
                modifiers: parse_modifiers(&json["modifiers"])?,
                roster: parse_roster(&json["roster"]),
                allow_enhanced_render_distance: json["allow_enhanced_render_distance"]
                    .as_bool()
                    .unwrap_or(false),
                allow_aircraft_selection: json["allow_aircraft_selection"]
                    .as_bool()
                    .unwrap_or(false),
            }));
        }
        self.dispatch(frame.ty, frame.payload);
        Ok(None)
    }

    pub fn send_chat(&mut self, text: &str) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::CHAT,
                payload: text.as_bytes().to_vec(),
            },
        )
    }

    pub fn send_exit(&mut self) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::EXIT,
                payload: Vec::new(),
            },
        )
    }

    /// Best-effort in-mission presence release: the shell unwound from the
    /// mission back to the lobby/menu while the lobby connection stays
    /// open for a rematch. The server drops the running epoch once every
    /// seated player reports out.
    pub fn send_mission_exit(&mut self) -> Result<(), String> {
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::MISSION_EXIT,
                payload: Vec::new(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{test_client_pair, NetSession};

    fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        // Minimal STORED zip: local headers + data only (the extractor stops
        // at the first non-local-header signature, so no central directory is
        // needed for the test).
        let mut out = Vec::new();
        for (name, data) in entries {
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = stored
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc (unused)
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn stored_zip_extracts_flat_entries() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-zip-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let zip = stored_zip(&[("C1M1.MIS", b"mis-bytes"), ("C1M1.POS", b"pos-bytes")]);
        let names = extract_stored_zip(&zip, &dir).unwrap();
        assert_eq!(names, vec!["C1M1.MIS".to_string(), "C1M1.POS".to_string()]);
        assert_eq!(std::fs::read(dir.join("C1M1.MIS")).unwrap(), b"mis-bytes");
        assert_eq!(bundle_mission_stem(&names).as_deref(), Some("C1M1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stored_zip_rejects_unsafe_names() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-zip-test-bad-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let zip = stored_zip(&[("../escape.mis", b"x")]);
        assert!(extract_stored_zip(&zip, &dir).is_err());
    }

    #[test]
    fn stored_zip_malformed_trailing_entry_writes_no_files() {
        let dir = std::env::temp_dir().join(format!(
            "comanche-zip-test-truncated-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut zip = stored_zip(&[("GOOD.MIS", b"good")]);
        zip.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        zip.extend_from_slice(&[0u8; 10]);
        assert!(extract_stored_zip(&zip, &dir).is_err());
        assert!(!dir.join("GOOD.MIS").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|byte_index| u8::from_str_radix(&hex[byte_index..byte_index + 2], 16).unwrap())
            .collect()
    }

    fn mission_done_payload(size: usize, sha: &str) -> Vec<u8> {
        let mut payload = Vec::with_capacity(36);
        payload.extend_from_slice(&(size as u32).to_le_bytes());
        payload.extend_from_slice(&hex_bytes(sha));
        payload
    }

    fn mission_chunk_payload(offset: usize, bytes: &[u8]) -> Vec<u8> {
        let mut payload = Vec::with_capacity(4 + bytes.len());
        payload.extend_from_slice(&(offset as u32).to_le_bytes());
        payload.extend_from_slice(bytes);
        payload
    }

    #[test]
    fn player_rename_write_uses_rename_frame() {
        let (mut client, mut server) = test_client_pair();
        client.set_player_name("Renamed").unwrap();
        let frame = read_frame(&mut server).unwrap().expect("rename frame");
        assert_eq!(frame.ty, ty::RENAME);
        let json: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
        assert_eq!(json["name"], "Renamed");
    }

    /// A waiting-lobby snapshot is the live administration channel: it
    /// renames the joined client in place, swaps its mission reference, and
    /// starts a bundle transfer whose verified terminal hash is acknowledged
    /// back to the server. The resulting START may name only that hash.
    #[test]
    fn lobby_state_pushes_rename_mission_sync_and_start_hash_gate() {
        let (mut client, mut server) = test_client_pair();
        let bundle = stored_zip(&[("NEW01.MIS", b"new-mis"), ("NEW01.POS", b"new-pos")]);
        let sha = sha256_hex(&bundle);
        client.dispatch(
            ty::LOBBY_STATE,
            serde_json::to_vec(&json!({
                "name": "Renamed Lobby",
                "state": "waiting",
                "mission_ref": "custom:new01",
                "mission_sha256": sha,
                "death_policy": "spectate_until_wipe",
                "roster": [{"slot": 0, "name": "p", "ready": false, "mission_synced": false}],
            }))
            .unwrap(),
        );
        assert_eq!(client.accept.lobby_name, "Renamed Lobby");
        assert_eq!(client.accept.mission_ref, "custom:new01");
        assert_eq!(client.accept.mission_sha256, sha);
        assert_eq!(client.accept.death_policy, "spectate_until_wipe");
        assert!(client.mission_download_active());
        let request = read_frame(&mut server).unwrap().expect("mission request");
        assert_eq!(request.ty, ty::MISSION_REQUEST);

        let mut chunk = Vec::with_capacity(4 + bundle.len());
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk.extend_from_slice(&bundle);
        client.dispatch(ty::MISSION_CHUNK, chunk);
        client.dispatch(ty::MISSION_DONE, mission_done_payload(bundle.len(), &sha));
        assert_eq!(client.mission_bundle.as_deref(), Some(bundle.as_slice()));
        assert_eq!(client.verified_mission_sha256(), sha);
        assert_eq!(client.mission_sync_version(), 1);
        assert!(client.mission_assets_synced());
        assert!(client.mission_sync_error().is_none());
        let ack = read_frame(&mut server).unwrap().expect("mission ack");
        assert_eq!(ack.ty, ty::MISSION_ACK);
        let ack_json: serde_json::Value = serde_json::from_slice(&ack.payload).unwrap();
        assert_eq!(ack_json["mission_sha256"], json!(sha));
        assert!(ack_json.get("error").is_none());

        let start = Frame::json(
            ty::START,
            json!({"tick": 0, "epoch": 1, "mission_sha256": sha, "modifiers": {}, "roster": [], "sync_mode": "modern"}),
        );
        assert!(client.handle_start_phase(start).unwrap().is_some());
        let stale = Frame::json(
            ty::START,
            json!({"tick": 0, "epoch": 2, "mission_sha256": "stale", "modifiers": {}, "roster": [], "sync_mode": "modern"}),
        );
        let error = client.handle_start_phase(stale).unwrap_err();
        assert!(error.contains("verified local bundle"), "{error}");
    }

    /// A mission swap during an active transfer cannot overlap chunk streams
    /// (chunks carry no generation). The old stream is drained honestly, but
    /// its now-stale bytes are not installed or exposed to the asset cache;
    /// only then is the replacement bundle requested and verified.
    #[test]
    fn superseded_download_is_not_installed_then_current_bundle_wins() {
        let (mut client, mut server) = test_client_pair();
        let bundle_a = stored_zip(&[("AAAA01.MIS", b"a")]);
        let bundle_b = stored_zip(&[("BBBB01.MIS", b"b")]);
        let sha_a = sha256_hex(&bundle_a);
        let sha_b = sha256_hex(&bundle_b);
        let push = |sha: &str| {
            serde_json::to_vec(&json!({
                "state": "waiting",
                "mission_sha256": sha,
                "roster": [{"slot": 0, "mission_synced": false}],
            }))
            .unwrap()
        };

        client.dispatch(ty::LOBBY_STATE, push(&sha_a));
        assert_eq!(
            read_frame(&mut server).unwrap().unwrap().ty,
            ty::MISSION_REQUEST
        );
        let split = bundle_a.len() / 2;
        client.dispatch(
            ty::MISSION_CHUNK,
            mission_chunk_payload(0, &bundle_a[..split]),
        );

        // B replaces A mid-stream. No second request can be sent yet; the
        // client must first drain A through DONE to keep framing aligned.
        client.dispatch(ty::LOBBY_STATE, push(&sha_b));
        client.dispatch(
            ty::MISSION_CHUNK,
            mission_chunk_payload(split, &bundle_a[split..]),
        );
        client.dispatch(
            ty::MISSION_DONE,
            mission_done_payload(bundle_a.len(), &sha_a),
        );
        assert!(
            client.mission_bundle.is_none(),
            "stale A bytes must not install"
        );
        assert_eq!(client.mission_sync_version(), 0);
        let stale_ack = read_frame(&mut server).unwrap().expect("stale ack");
        assert_eq!(stale_ack.ty, ty::MISSION_ACK);
        let stale_json: serde_json::Value = serde_json::from_slice(&stale_ack.payload).unwrap();
        assert_eq!(stale_json["mission_sha256"], json!(sha_a));
        let replacement_request = read_frame(&mut server)
            .unwrap()
            .expect("replacement request");
        assert_eq!(replacement_request.ty, ty::MISSION_REQUEST);

        client.dispatch(ty::MISSION_CHUNK, mission_chunk_payload(0, &bundle_b));
        client.dispatch(
            ty::MISSION_DONE,
            mission_done_payload(bundle_b.len(), &sha_b),
        );
        assert_eq!(client.mission_bundle.as_deref(), Some(bundle_b.as_slice()));
        assert_eq!(client.verified_mission_sha256(), sha_b);
        assert_eq!(client.mission_sync_version(), 1);
        let ack = read_frame(&mut server).unwrap().expect("current ack");
        assert_eq!(ack.ty, ty::MISSION_ACK);
        let ack_json: serde_json::Value = serde_json::from_slice(&ack.payload).unwrap();
        assert_eq!(ack_json["mission_sha256"], json!(sha_b));
    }

    /// A corrupt transfer is explicitly acknowledged as a failure and does
    /// not replace the last verified bundle. This is the local half of the
    /// server roster's visible `mission_sync_error` state.
    #[test]
    fn failed_mission_download_reports_error_and_preserves_verified_bundle() {
        let (mut client, mut server) = test_client_pair();
        let old_bundle = stored_zip(&[("OLD01.MIS", b"old")]);
        let new_bundle = stored_zip(&[("NEW01.MIS", b"new")]);
        let old_sha = sha256_hex(&old_bundle);
        let new_sha = sha256_hex(&new_bundle);
        client.mission_bundle = Some(old_bundle.clone());
        client.verified_mission_sha256 = old_sha.clone();
        client.server_mission_ack_sha256 = old_sha.clone();

        client.dispatch(
            ty::LOBBY_STATE,
            serde_json::to_vec(&json!({
                "state": "waiting",
                "mission_ref": "custom:new01",
                "mission_sha256": new_sha,
                "roster": [{"slot": 0, "mission_synced": false}],
            }))
            .unwrap(),
        );
        let request = read_frame(&mut server).unwrap().expect("mission request");
        assert_eq!(request.ty, ty::MISSION_REQUEST);
        let mut chunk = Vec::with_capacity(4 + new_bundle.len());
        chunk.extend_from_slice(&0u32.to_le_bytes());
        chunk.extend_from_slice(&new_bundle);
        client.dispatch(ty::MISSION_CHUNK, chunk);
        // Correct size, wrong terminal hash: bytes must not be installed.
        let bad_sha = sha256_hex(b"not the bundle");
        client.dispatch(
            ty::MISSION_DONE,
            mission_done_payload(new_bundle.len(), &bad_sha),
        );

        assert_eq!(
            client.mission_bundle.as_deref(),
            Some(old_bundle.as_slice())
        );
        assert_eq!(client.verified_mission_sha256(), old_sha);
        assert!(!client.mission_assets_synced());
        assert_eq!(
            client.mission_sync_error(),
            Some("mission bundle sha256 mismatch")
        );
        let ack = read_frame(&mut server).unwrap().expect("failure ack");
        assert_eq!(ack.ty, ty::MISSION_ACK);
        let ack_json: serde_json::Value = serde_json::from_slice(&ack.payload).unwrap();
        assert_eq!(ack_json["error"], "mission bundle sha256 mismatch");
    }

    /// Repeated swaps can return to bytes already verified while a now-stale
    /// download is still draining. The client re-acknowledges the current
    /// hash immediately; when the obsolete stream ends it is reported but
    /// does not trigger a redundant download of bytes already present.
    #[test]
    fn back_swap_reacks_verified_hash_and_stale_done_does_not_redownload() {
        let (mut client, mut server) = test_client_pair();
        let bundle_a = stored_zip(&[("AAAA01.MIS", b"a")]);
        let bundle_b = stored_zip(&[("BBBB01.MIS", b"b")]);
        let sha_a = sha256_hex(&bundle_a);
        let sha_b = sha256_hex(&bundle_b);
        client.accept.mission_sha256 = sha_a.clone();
        client.mission_bundle = Some(bundle_a.clone());
        client.verified_mission_sha256 = sha_a.clone();
        client.server_mission_ack_sha256 = sha_a.clone();
        let push = |sha: &str| {
            serde_json::to_vec(&json!({
                "state": "waiting",
                "mission_sha256": sha,
                "roster": [{"slot": 0, "mission_synced": false}],
            }))
            .unwrap()
        };

        client.dispatch(ty::LOBBY_STATE, push(&sha_b));
        assert_eq!(
            read_frame(&mut server).unwrap().unwrap().ty,
            ty::MISSION_REQUEST
        );
        client.dispatch(ty::MISSION_CHUNK, mission_chunk_payload(0, &bundle_b));
        client.dispatch(ty::LOBBY_STATE, push(&sha_a));
        let reack = read_frame(&mut server).unwrap().expect("A reack");
        assert_eq!(reack.ty, ty::MISSION_ACK);
        let reack_json: serde_json::Value = serde_json::from_slice(&reack.payload).unwrap();
        assert_eq!(reack_json["mission_sha256"], json!(sha_a));

        client.dispatch(
            ty::MISSION_DONE,
            mission_done_payload(bundle_b.len(), &sha_b),
        );
        assert_eq!(client.mission_bundle.as_deref(), Some(bundle_a.as_slice()));
        assert_eq!(client.verified_mission_sha256(), sha_a);
        let stale_ack = read_frame(&mut server).unwrap().expect("stale B ack");
        assert_eq!(stale_ack.ty, ty::MISSION_ACK);
        server
            .set_read_timeout(Some(std::time::Duration::from_millis(50)))
            .unwrap();
        assert!(
            read_frame(&mut server).is_err(),
            "stale DONE must not request A again"
        );
    }

    /// Hash transitions A→B→A invalidate the server-side acknowledgement
    /// even though the client still possesses A. Roster truth in the push
    /// therefore forces one re-ack for the same verified bytes instead of
    /// trusting the local ack cache and deadlocking the launch gate.
    #[test]
    fn roster_unsynced_state_reacks_already_verified_hash() {
        let (mut client, mut server) = test_client_pair();
        let bundle = stored_zip(&[("SAME01.MIS", b"same")]);
        let sha = sha256_hex(&bundle);
        client.accept.mission_sha256 = sha.clone();
        client.mission_bundle = Some(bundle);
        client.verified_mission_sha256 = sha.clone();
        client.server_mission_ack_sha256 = sha.clone();

        client.dispatch(
            ty::LOBBY_STATE,
            serde_json::to_vec(&json!({
                "state": "waiting",
                "mission_sha256": sha,
                "roster": [{"slot": 0, "mission_synced": false}],
            }))
            .unwrap(),
        );
        assert!(!client.mission_download_active());
        let ack = read_frame(&mut server).unwrap().expect("re-ack");
        assert_eq!(ack.ty, ty::MISSION_ACK);
        let ack_json: serde_json::Value = serde_json::from_slice(&ack.payload).unwrap();
        assert_eq!(ack_json["mission_sha256"], json!(sha));
        assert!(ack_json.get("error").is_none());
    }

    #[test]
    fn parse_modifiers_defaults_and_roundtrip() {
        // Missing payload → oracle defaults.
        let modifiers = parse_modifiers(&json!({})).unwrap();
        assert_eq!(modifiers.ammo_multiplier, 1.0);
        assert_eq!(modifiers.death_policy, "manual_respawn");
        assert!(!modifiers.infinite_ammo);
        assert_eq!(modifiers.weather_override, None);
        assert!(modifiers.gameplay_tuning.is_none());

        // A full server-shaped payload parses every field, and unknown
        // future policies survive verbatim for forward compatibility.
        let modifiers = parse_modifiers(&json!({
            "ammo_multiplier": 2.5,
            "player_damage_scale": 0.5,
            "enemy_damage_scale": 3.0,
            "infinite_ammo": true,
            "invulnerable_players": true,
            "weather_override": 2,
            "death_policy": "future_policy",
            "custom_flags": {"x": 1},
        }))
        .unwrap();
        assert_eq!(modifiers.ammo_multiplier, 2.5);
        assert_eq!(modifiers.player_damage_scale, 0.5);
        assert_eq!(modifiers.enemy_damage_scale, 3.0);
        assert!(modifiers.infinite_ammo && modifiers.invulnerable_players);
        assert_eq!(modifiers.weather_override, Some(2));
        assert_eq!(modifiers.death_policy, "future_policy");
        assert_eq!(modifiers.custom_flags["x"], json!(1));
    }

    #[test]
    fn parse_modifiers_gameplay_tuning_validates() {
        // A well-formed profile parses into the sim type.
        let modifiers = parse_modifiers(&json!({
            "tuning": {
                "player": {"health": 200, "range": 100, "ammo": 50, "weapons": ["cannon"]},
                "allies": {"health": 25, "range": 400, "ammo": 0, "weapons": []},
                "enemies": {"health": 100, "range": 100, "ammo": 100, "weapons": ["ground_missiles", "stingers"]},
            }
        }))
        .unwrap();
        let tuning = modifiers.gameplay_tuning.expect("tuning profile");
        assert_eq!(tuning.player.health_percent, 200);
        assert_eq!(tuning.player.ammo_percent, 50);
        assert!(tuning
            .player
            .weapon_disabled(cg_core::sim::weapon_toggle::CANNON));
        assert_eq!(tuning.enemies.disabled_weapons, 0x44);
        assert!(!tuning.is_stock());

        // Off-grid percentages and unknown weapon tokens reject the START.
        assert!(parse_modifiers(&json!({
            "tuning": {"player": {"health": 30}}
        }))
        .is_err());
        assert!(parse_modifiers(&json!({
            "tuning": {"enemies": {"weapons": ["lasers"]}}
        }))
        .is_err());
        assert!(parse_modifiers(&json!({"tuning": 42})).is_err());
        // Absent tuning stays stock.
        assert!(parse_modifiers(&json!({"tuning": null}))
            .unwrap()
            .gameplay_tuning
            .is_none());
    }

    #[test]
    fn start_frame_parses_epoch_sha_and_modifiers() {
        let (mut client, _server) = test_client_pair();
        client.verified_mission_sha256 = "deadbeef".into();
        let frame = Frame::json(
            ty::START,
            json!({
                "tick": 0,
                "epoch": 7,
                "mission_sha256": "deadbeef",
                "modifiers": {"death_policy": "hardcore_wipe", "infinite_ammo": true},
                "roster": [{"slot": 0, "name": "p", "ready": true}],
                "sync_mode": "modern",
            }),
        );
        let start = client
            .handle_start_phase(frame)
            .unwrap()
            .expect("START parse");
        assert_eq!(start.epoch, 7);
        assert_eq!(start.mission_sha256, "deadbeef");
        assert_eq!(start.modifiers.death_policy, "hardcore_wipe");
        assert!(start.modifiers.infinite_ammo);
        assert_eq!(start.roster.len(), 1);
        // A missing-epoch START from a pre-epoch server defaults to zero.
        let frame = Frame::json(ty::START, json!({"tick": 0, "modifiers": {}, "roster": [], "sync_mode": "modern"}));
        let start = client.handle_start_phase(frame).unwrap().unwrap();
        assert_eq!(start.epoch, 0);
        assert_eq!(start.mission_sha256, "");
        assert_eq!(start.modifiers.death_policy, "manual_respawn");
    }

    #[test]
    fn start_frame_parses_enhancement_fields() {
        let (mut client, _server) = test_client_pair();
        client.verified_mission_sha256 = "ab".into();
        // Enhanced epoch: gameplay flags inside modifiers.custom_flags (the
        // server-injected carrier) plus the top-level render permission.
        let frame = Frame::json(
            ty::START,
            json!({
                "tick": 0,
                "epoch": 3,
                "mission_sha256": "ab",
                "modifiers": {"custom_flags": {"enhanced_rockets": true, "enhanced_cannon": true, "enhanced_hellfires": true}},
                "roster": [],
                "allow_enhanced_render_distance": true,
                "sync_mode": "modern",
            }),
        );
        let start = client
            .handle_start_phase(frame)
            .unwrap()
            .expect("START parse");
        assert_eq!(start.modifiers.custom_flags["enhanced_rockets"], json!(true));
        assert_eq!(start.modifiers.custom_flags["enhanced_cannon"], json!(true));
        assert_eq!(start.modifiers.custom_flags["enhanced_hellfires"], json!(true));
        assert!(start.allow_enhanced_render_distance);
        let session = NetSession::new(client, &start);
        assert!(session.allow_enhanced_render_distance);

        // Stock epoch: absent keys resolve to stock/deny - a pre-enhancement
        // server can never accidentally grant the visual preset.
        let (mut client, _server) = test_client_pair();
        let frame = Frame::json(ty::START, json!({"tick": 0, "modifiers": {}, "roster": [], "sync_mode": "modern"}));
        let start = client.handle_start_phase(frame).unwrap().unwrap();
        assert!(!start.allow_enhanced_render_distance);
        let session = NetSession::new(client, &start);
        assert!(!session.allow_enhanced_render_distance);
    }

    #[test]
    fn resolve_server_addr_defaults_port_and_accepts_hosts() {
        // Bare IPv4 / IPv6 literals take the default game port.
        assert_eq!(
            resolve_server_addr("192.0.2.10").unwrap(),
            "192.0.2.10:7777".parse().unwrap()
        );
        assert_eq!(
            resolve_server_addr("::1").unwrap(),
            "[::1]:7777".parse().unwrap()
        );
        // host:port and bracketed IPv6 pass through unchanged.
        assert_eq!(
            resolve_server_addr("192.0.2.10:9999").unwrap(),
            "192.0.2.10:9999".parse().unwrap()
        );
        assert_eq!(
            resolve_server_addr("[::1]:9999").unwrap(),
            "[::1]:9999".parse().unwrap()
        );
        // Bare DNS names resolve with the default port. `localhost` is
        // guaranteed resolvable on every test host; an external name
        // would make the test network-dependent.
        let resolved = resolve_server_addr("localhost").unwrap();
        assert_eq!(resolved.port(), 7777);
        assert!(resolved.ip().is_loopback());
        // DNS name with an explicit port keeps it.
        let resolved = resolve_server_addr("localhost:9999").unwrap();
        assert_eq!(resolved.port(), 9999);
        // Empty input errors rather than panicking.
        assert!(resolve_server_addr("").is_err());
        assert!(resolve_server_addr("   ").is_err());
    }

    #[test]
    fn start_rejects_legacy_sync_modes() {
        let (mut client, _server) = test_client_pair();
        for sync_mode in ["lockstep", "authoritative"] {
            let frame = Frame::json(
                ty::START,
                json!({"tick": 0, "epoch": 1, "mission_sha256": "", "modifiers": {}, "roster": [], "sync_mode": sync_mode}),
            );
            let error = client.handle_start_phase(frame).unwrap_err();
            assert!(
                error.contains("unsupported sync mode"),
                "legacy mode {sync_mode} was not clearly rejected: {error}"
            );
        }
    }

    #[test]
    fn join_frame_advertises_capability_set() {
        // Capture the JOIN frame `connect` emits: a loopback listener
        // reads one frame then drops the connection (connect errors
        // afterwards - the assertion is on the wire bytes).
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let frame = read_frame(&mut stream).unwrap().expect("JOIN frame");
            tx.send(frame).unwrap();
        });
        let _ = NetClient::connect(&addr, 1, "probe", "");
        let frame = rx.recv().unwrap();
        assert_eq!(frame.ty, ty::JOIN);
        let json: serde_json::Value = serde_json::from_slice(&frame.payload).unwrap();
        assert_eq!(
            json["version"].as_u64(),
            Some(u64::from(cg_netproto::PROTO_VERSION))
        );
        assert_eq!(
            json["modern_codec_version"].as_u64(),
            Some(u64::from(cg_netproto::CODEC_VERSION))
        );
        assert_eq!(
            json["capabilities"],
            json!([
                "enhanced_rockets",
                "enhanced_cannon",
                "enhanced_hellfires",
                "gameplay_tuning",
                "mission_sync",
                "loadout_selection",
                "aircraft_selection",
                "modern_mp_v2",
                "join_auth"
            ])
        );
    }
}
