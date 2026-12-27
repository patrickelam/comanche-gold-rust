//! Server-authoritative game protocol. TCP framing:
//! `[u16 LE payload_len][u8 msg_type][payload]`. Handshake/lifecycle payloads
//! are JSON; state input, acknowledgement, baseline, and world-update frames
//! use the compact versioned `cg-netproto` encodings.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const PROTO_VERSION: u8 = cg_netproto::PROTO_VERSION;
pub const MAX_FRAME: usize = 1 << 20;

/// Clients parse and apply the START-locked enhanced-rockets gameplay flag.
pub const CAPABILITY_ENHANCED_ROCKETS: &str = "enhanced_rockets";
/// Clients parse and apply the START-locked advanced-cannon fire-control flag.
pub const CAPABILITY_ENHANCED_CANNON: &str = "enhanced_cannon";
/// Clients parse and apply the START-locked fire-and-forget Hellfire
/// guidance enhancement.
pub const CAPABILITY_ENHANCED_HELLFIRES: &str = "enhanced_hellfires";
/// Clients parse and apply the START-locked gameplay tuning profile.
pub const CAPABILITY_GAMEPLAY_TUNING: &str = "gameplay_tuning";
/// Clients implement the mandatory mission-bundle transfer/ack handshake.
pub const CAPABILITY_MISSION_SYNC: &str = "mission_sync";
/// Clients parse and apply per-player preflight loadout selections.
pub const CAPABILITY_LOADOUT_SELECTION: &str = "loadout_selection";
/// Clients implement the thin-client server-authoritative wire family.
pub const CAPABILITY_MULTIPLAYER: &str = cg_netproto::CAPABILITY_MULTIPLAYER;
/// Clients parse and apply per-player aircraft selections: they render
/// remote player helicopters with the selected airframe model and predict
/// their own lane with the selected vehicle profile.
pub const CAPABILITY_AIRCRAFT_SELECTION: &str = "aircraft_selection";
/// Clients implement nonce-bound lobby-password proof instead of plaintext
/// password transmission.
pub const CAPABILITY_JOIN_AUTH: &str = "join_auth";

/// Shared codec version for all `0x40..=0x45` state wire messages.
pub const CODEC_VERSION: u8 = cg_netproto::CODEC_VERSION;

/// Wire message types.
pub mod ty {
    /// C→S JSON `JoinRequest` — first frame on a connection.
    pub const JOIN: u8 = 0x01;
    /// S→C JSON `JoinAccept`.
    pub const JOIN_ACCEPT: u8 = 0x02;
    /// S→C JSON `{reason}`.
    pub const JOIN_REJECT: u8 = 0x03;
    /// C→S empty — request the current mission bundle.
    pub const MISSION_REQUEST: u8 = 0x04;
    /// S→C `u32 offset || bytes` — one chunk of the zip bundle.
    pub const MISSION_CHUNK: u8 = 0x05;
    /// S→C `u32 size || [u8;32] sha256` — end of bundle stream.
    pub const MISSION_DONE: u8 = 0x06;
    /// C→S `u8 ready(0|1)`.
    pub const READY: u8 = 0x07;
    /// C→S empty — request lobby start or in-progress rejoin state.
    pub const START_REQUEST: u8 = 0x08;
    /// S→C JSON `{tick, epoch, mission_sha256, modifiers, roster,
    /// allow_enhanced_render_distance, sync_mode}`.
    pub const START: u8 = 0x09;
    /// Both directions — `u8 slot | utf8 text` (client omits slot).
    pub const CHAT: u8 = 0x12;
    /// Both directions — `u8 slot` (client sends empty payload).
    pub const EXIT: u8 = 0x13;
    /// S→C JSON `LobbySnapshot` — roster/state update.
    pub const LOBBY_STATE: u8 = 0x16;
    /// S→C `u8 slot` — kicked (payload slot == own slot ⇒ you were kicked).
    pub const KICKED: u8 = 0x17;
    /// S→C `u8 slot` — peer left.
    pub const PEER_LEFT: u8 = 0x18;
    /// C→S empty — pre-join request for the server's lobby list.
    pub const LOBBY_LIST_REQ: u8 = 0x19;
    /// S→C JSON `{"lobbies": [lobby snapshot, ...]}`.
    pub const LOBBY_LIST: u8 = 0x1a;
    /// S→C JSON `{tick, state}` — server-decided terminal outcome emitted
    /// before an epoch resets to waiting.
    pub const MISSION_RESULT: u8 = 0x1c;
    /// C→S JSON `{mission_sha256, error?}` — mission transfer verification.
    pub const MISSION_ACK: u8 = 0x1d;
    /// C→S JSON `LoadoutSelection` — preflight stores chosen while waiting.
    pub const LOADOUT: u8 = 0x1e;
    /// C→S JSON `PlayerRename` — display-name edit while waiting.
    pub const RENAME: u8 = 0x1f;
    /// C→S over UDP only — `u32 lobby_id | u8 slot | u64 token`.
    pub const UDP_BIND: u8 = 0x20;
    /// S→C JSON `JoinChallenge` — nonce-bound lobby-password proof request.
    pub const JOIN_CHALLENGE: u8 = 0x21;
    /// C→S JSON `JoinAuth` — response to `JOIN_CHALLENGE`.
    pub const JOIN_AUTH: u8 = 0x22;
    /// C→S empty — the sender has unwound from the mission back to the
    /// lobby/menu shell (death exit, escape-menu quit, debrief dismiss).
    /// When every seated player has exited, a running lobby resets to
    /// waiting rather than simulating an empty world. The lobby connection
    /// itself stays open — rematch-ready.
    pub const MISSION_EXIT: u8 = 0x23;
    /// C→S JSON `AircraftSelection` — flyable airframe chosen while waiting.
    pub const AIRCRAFT: u8 = 0x24;
    /// S→C JSON `{message}` — fatal notice before socket close.
    pub const CLOSE: u8 = 0x7f;

    /// State-sync frames, re-exported from the shared codec crate.
    pub const INPUT: u8 = cg_netproto::ty::INPUT;
    pub const INPUT_ACK: u8 = cg_netproto::ty::INPUT_ACK;
    pub const BASELINE_CHUNK: u8 = cg_netproto::ty::BASELINE_CHUNK;
    pub const BASELINE_ACK: u8 = cg_netproto::ty::BASELINE_ACK;
    pub const WORLD_DELTA: u8 = cg_netproto::ty::WORLD_DELTA;
    pub const RESYNC_REQ: u8 = cg_netproto::ty::RESYNC_REQ;
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinRequest {
    pub version: u8,
    pub lobby_id: u32,
    pub player_name: String,
    #[serde(default)]
    pub password: String,
    /// Hex SHA-256 of the mission bundle the client already has; empty means
    /// "serve me the bundle".
    #[serde(default)]
    pub mission_sha256: String,
    /// Capability tokens this client understands.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// Exact state-sync payload codec revision this client speaks. Missing or
    /// mismatched values are rejected for state-sync lobbies before seating.
    /// Wire key remains `modern_codec_version` for protocol compatibility.
    #[serde(default, rename = "modern_codec_version")]
    pub codec_version: u8,
}

/// Server challenge for a password-protected lobby. The client proves
/// knowledge of the password by binding its salted verifier to this nonce and
/// the exact byte serialization of its JOIN frame.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinChallenge {
    pub scheme: String,
    pub password_salt: String,
    pub nonce: String,
    pub join_sha256: String,
}

/// Client response to [`JoinChallenge`]. `response` is lowercase hex of:
/// `sha256("cg-join-auth-v1|" + nonce + "|" + join_sha256 + "|" + password_hash)`
/// where `password_hash` is lowercase hex of `sha256(password_salt + password)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinAuth {
    pub response: String,
}

pub const JOIN_AUTH_SCHEME: &str = "cg-join-auth-v1";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinAccept {
    pub slot: u8,
    pub lobby_id: u32,
    pub lobby_name: String,
    pub mode: String,
    /// `waiting` or `running`.
    pub state: String,
    pub min_players: u8,
    pub max_players: u8,
    /// `retail:<stem>` or `custom:<id>`.
    pub mission_ref: String,
    pub mission_sha256: String,
    pub mission_size: u32,
    pub modifiers: serde_json::Value,
    pub roster: Vec<RosterEntry>,
    #[serde(default)]
    pub enhanced_rockets: bool,
    #[serde(default)]
    pub enhanced_cannon: bool,
    #[serde(default)]
    pub enhanced_hellfires: bool,
    #[serde(default)]
    pub allow_enhanced_render_distance: bool,
    /// Lobby permission: players may select non-Comanche aircraft. When
    /// false, selections are rejected and every player flies the Comanche.
    #[serde(default)]
    pub allow_aircraft_selection: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub udp_token: Option<u64>,
    /// Always `"modern"`.
    #[serde(default)]
    pub sync_mode: String,
    /// Server's exact state-sync payload codec revision, confirmed during JOIN.
    /// Wire key remains `modern_codec_version` for protocol compatibility.
    #[serde(default, rename = "modern_codec_version")]
    pub codec_version: u8,
}

/// Client acknowledgement after a mission-bundle download attempt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionAck {
    pub mission_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Finite stores chosen on the preflight loadout screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadoutSelection {
    pub rockets: u8,
    pub stingers: u8,
    pub hellfires: u8,
    #[serde(default)]
    pub show_efams: bool,
}

/// Waiting-lobby display-name edit for the sending player's roster slot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerRename {
    pub name: String,
}

/// Waiting-lobby aircraft selection for the sending player's roster slot.
/// The id names an airframe of the baked shared roster (`cg-aircraft`);
/// unknown ids are rejected, and the selection is ignored entirely when
/// the lobby forbids aircraft selection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AircraftSelection {
    pub aircraft: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RosterEntry {
    pub slot: u8,
    pub name: String,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loadout: Option<LoadoutSelection>,
    /// Selected aircraft id (embedded shared roster section). Absent means
    /// the oracle Comanche — the default every fallback resolves to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aircraft: Option<String>,
    #[serde(default)]
    pub mission_synced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_sync_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LobbySnapshot {
    pub lobby_id: u32,
    pub name: String,
    pub state: String,
    #[serde(default)]
    pub mission_ref: String,
    #[serde(default)]
    pub mission_sha256: String,
    #[serde(default)]
    pub mission_size: u32,
    pub roster: Vec<RosterEntry>,
    #[serde(default)]
    pub enhanced_rockets: bool,
    #[serde(default)]
    pub enhanced_cannon: bool,
    #[serde(default)]
    pub enhanced_hellfires: bool,
    #[serde(default)]
    pub allow_enhanced_render_distance: bool,
    #[serde(default)]
    pub allow_aircraft_selection: bool,
    #[serde(default)]
    pub gameplay_tuning: Option<serde_json::Value>,
    /// Respawn/death ruleset currently selected for the next START.
    #[serde(default = "manual_respawn")]
    pub death_policy: String,
    /// Always `"modern"`.
    #[serde(default)]
    pub sync_mode: String,
}

/// One framed message on the wire.
#[derive(Debug, Clone)]
pub struct Frame {
    pub ty: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn json<T: Serialize>(ty: u8, v: &T) -> Frame {
        Frame { ty, payload: serde_json::to_vec(v).unwrap_or_default() }
    }
    pub fn parse_json<'a, T: Deserialize<'a>>(&'a self) -> Result<T, String> {
        serde_json::from_slice(&self.payload).map_err(|err| format!("json: {err}"))
    }
}

/// Encode one frame: `[u16 len][u8 type][payload]`.
pub fn encode(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + frame.payload.len());
    out.extend_from_slice(&(frame.payload.len() as u16).to_le_bytes());
    out.push(frame.ty);
    out.extend_from_slice(&frame.payload);
    out
}

/// Read one frame from an async stream. Returns `Ok(None)` on clean EOF.
pub async fn read_frame<R: AsyncReadExt + Unpin>(r: &mut R) -> std::io::Result<Option<Frame>> {
    let mut hdr = [0u8; 3];
    match r.read_exact(&mut hdr).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
    if len > MAX_FRAME {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).await?;
    Ok(Some(Frame { ty: hdr[2], payload }))
}

pub async fn write_frame<W: AsyncWriteExt + Unpin>(w: &mut W, frame: &Frame) -> std::io::Result<()> {
    w.write_all(&encode(frame)).await
}

/// What happens when a player helicopter is destroyed.
pub const DEATH_POLICIES: &[&str] = &["manual_respawn", "spectate_until_wipe", "hardcore_wipe"];

/// Legacy creation/default value for the removed automatic-respawn policy.
/// Persisted server defaults migrate to `manual_respawn`; new lobby writes
/// reject it rather than silently selecting a different ruleset.
pub const LEGACY_ORACLE_DEATH_POLICY: &str = "oracle_respawn";

/// Validate a death-policy value accepted for new lobby creation or edits.
pub fn validate_death_policy(policy: &str) -> Result<(), String> {
    if DEATH_POLICIES.contains(&policy) {
        Ok(())
    } else {
        Err(format!(
            "death_policy must be one of: {}",
            DEATH_POLICIES.join(", ")
        ))
    }
}

/// Deterministic game modifiers locked into the lobby start packet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Modifiers {
    #[serde(default = "one")]
    pub ammo_multiplier: f64,
    #[serde(default = "one")]
    pub player_damage_scale: f64,
    #[serde(default = "one")]
    pub enemy_damage_scale: f64,
    #[serde(default)]
    pub infinite_ammo: bool,
    #[serde(default)]
    pub invulnerable_players: bool,
    #[serde(default)]
    pub weather_override: Option<i32>,
    #[serde(default = "manual_respawn")]
    pub death_policy: String,
    #[serde(default)]
    pub custom_flags: std::collections::BTreeMap<String, serde_json::Value>,
}
fn one() -> f64 {
    1.0
}
fn manual_respawn() -> String {
    "manual_respawn".into()
}
impl Default for Modifiers {
    fn default() -> Self {
        Modifiers {
            ammo_multiplier: 1.0,
            player_damage_scale: 1.0,
            enemy_damage_scale: 1.0,
            infinite_ammo: false,
            invulnerable_players: false,
            weather_override: None,
            death_policy: "manual_respawn".into(),
            custom_flags: Default::default(),
        }
    }
}
