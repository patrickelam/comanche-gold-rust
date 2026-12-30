//! Multi-lobby server-authoritative game service. One `LobbyManager`
//! owns every lobby; each lobby seats 1–10 players, synchronizes the mission
//! bundle, binds optional UDP input transport, runs the server simulation
//! epoch, and emits snapshots for `/ws/lobbies`.

use crate::auth::LoginThrottle;
use crate::proto::{self, Frame, JoinAccept, JoinRequest, Modifiers, RosterEntry, ty};
use crate::epoch_assets::{self, EpochAssetConfig};
use crate::game_epoch::{
    self, ClientTransportStats, EntityTelemetry, GameEpoch, GameEpochEvent, GameEpochStats,
    PlayerPositionTelemetry, WorldStreamStats,
};
use cg_core::sim::GameplayTuning;
use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

mod conn;
mod control;
mod transport_metrics;

use transport_metrics::{note_stream_burst, ClientTransportMeter};

pub use conn::{serve_game, serve_udp};
pub use crate::tuning::{gameplay_tuning_from_json, gameplay_tuning_option_from_json, gameplay_tuning_to_json};

/// Bytes per mission-sync chunk.
const CHUNK: usize = 8192;

/// Per-player outbound frame queue bound. State-sync control-plane traffic is
/// small, while missed UDP world state is superseded by later updates; a
/// client whose TCP writer falls behind drops frames rather than growing
/// memory without bound. Dropped lifecycle frames surface as the client's
/// own timeout/close handling.
pub const PLAYER_QUEUE_CAP: usize = 1024;
/// Wall-clock debrief window after the authoritative terminal state is
/// reached. The server emits MISSION_RESULT and resets the lobby when this
/// grace expires.
const TERMINAL_RESET_GRACE: std::time::Duration = std::time::Duration::from_secs(10);
const KICK_REJOIN_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(60);
const CHAT_RATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);
const MAX_CHAT_PER_WINDOW: usize = 4;
const MAX_CHAT_CHARS: usize = 240;
const MISSION_DOWNLOAD_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);
const MAX_MISSION_DOWNLOADS_PER_WINDOW: usize = 4;

/// Epoch construction/execution seam used by every lobby. Production installs
/// `game_epoch::spawn`; integration hosts can substitute an epoch controller
/// when they are exercising lobby lifecycle semantics independently of retail
/// asset availability.
pub type EpochSpawnOutput = (
    GameEpoch,
    tokio::sync::mpsc::Receiver<GameEpochEvent>,
);
pub type EpochSpawner = dyn Fn(EpochAssetConfig) -> EpochSpawnOutput + Send + Sync + 'static;

/// Lobby display-name validation shared by creation and rename. Names are
/// trimmed, bounded for menu presentation, and reject control characters;
/// uniqueness is checked by the manager against every other live lobby.
fn validate_lobby_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("lobby name required".into());
    }
    if trimmed.chars().count() > 48 {
        return Err("lobby name must be at most 48 characters".into());
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err("lobby name must not contain control characters".into());
    }
    Ok(())
}

/// Lobby mode implied by a mission header's retail `mission_type` byte.
pub fn lobby_mode_for_mission_type(mission_type: i32) -> &'static str {
    if mission_type == 1 { "melee" } else { "coop" }
}

fn validate_lobby_mode(mode: &str) -> Result<(), String> {
    match mode {
        "coop" | "melee" => Ok(()),
        _ => Err("mode must be \"coop\" or \"melee\"".into()),
    }
}

/// Resolve one lane's gameplay airframe. Absent, forbidden, or unknown
/// selections use the roster Comanche rather than the oracle baseline so
/// server-authoritative lanes carry the same gameplay aircraft tuning as
/// interactive clients.
#[cfg(test)]
fn lane_vehicle_profile(allow_aircraft: bool, aircraft: Option<&str>) -> cg_core::VehicleProfile {
    if !allow_aircraft {
        return cg_aircraft::comanche_profile();
    }
    aircraft
        .and_then(cg_aircraft::resolve_profile)
        .unwrap_or_else(cg_aircraft::comanche_profile)
}

/// Resolve one lane's full player platform in the shared aircraft/ground id
/// namespace. Aircraft ids win ties for legacy compatibility; absent,
/// forbidden, or unknown selections use the roster Comanche.
fn lane_player_platform(allow_aircraft: bool, aircraft: Option<&str>) -> cg_core::PlayerPlatform {
    if !allow_aircraft {
        return cg_core::PlayerPlatform::COMANCHE;
    }
    aircraft
        .map(|id| {
            if let Some(aircraft) = cg_aircraft::resolve_profile(id) {
                cg_core::PlayerPlatform::Aircraft(aircraft)
            } else if let Some(ground) = cg_vehicles::resolve_profile(id) {
                cg_core::PlayerPlatform::Ground(ground)
            } else {
                cg_core::PlayerPlatform::COMANCHE
            }
        })
        .unwrap_or(cg_core::PlayerPlatform::COMANCHE)
}

/// Validate that a requested lobby mode agrees with the selected mission's
/// header type. The mission byte remains the gameplay authority, as in the
/// oracle; the lobby mode is therefore a constrained selector rather than
/// an override that converts missions.
pub fn validate_mode_mission_compatibility(
    mode: &str,
    mission_type: i32,
    mission_ref: &str,
) -> Result<(), String> {
    validate_lobby_mode(mode)?;
    let required = lobby_mode_for_mission_type(mission_type);
    if mode != required {
        return Err(format!(
            "mission {mission_ref} requires mode {required:?} (got {mode:?})"
        ));
    }
    Ok(())
}

/// Player display-name validation for waiting-lobby renames. The client
/// line editor accepts at most 63 ASCII bytes; using the same bound here
/// keeps every committable client edit valid while rejecting control bytes
/// from arbitrary protocol peers.
fn validate_player_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("player name required".into());
    }
    if trimmed.chars().count() > 63 {
        return Err("player name must be at most 63 characters".into());
    }
    if trimmed.chars().any(|ch| ch.is_control()) {
        return Err("player name must not contain control characters".into());
    }
    Ok(())
}

/// Parameters for `LobbyManager::create`.
pub struct NewLobby {
    pub name: String,
    /// `coop` | `melee`.
    pub mode: String,
    /// Mission-header type of the servable bundle (`0` co-op, `1` melee).
    pub mission_type: i32,
    pub min_players: u8,
    pub max_players: u8,
    pub join_password: Option<String>,
    /// `retail:<stem>` or `custom:<id>`.
    pub mission_ref: String,
    /// Serialized mission bundle (zip) served to peers on hash mismatch.
    pub mission_bytes: Vec<u8>,
    pub modifiers: Modifiers,
    /// Server-authoritative gameplay enhancement, fixed into START as
    /// `modifiers.custom_flags["enhanced_rockets"]` so every participant
    /// resolves the same option before tick 0. Enabling it requires every
    /// joined player to advertise the matching JOIN capability.
    pub enhanced_rockets: bool,
    /// Server-authoritative cannon fire-control enhancement, fixed into
    /// START as `modifiers.custom_flags["enhanced_cannon"]` under the same
    /// capability and deterministic-resolution rules as `enhanced_rockets`.
    pub enhanced_cannon: bool,
    /// Server-authoritative fire-and-forget Hellfire guidance enhancement,
    /// fixed into START as `modifiers.custom_flags["enhanced_hellfires"]`
    /// under the same capability and deterministic-resolution rules as the
    /// other gameplay enhancements.
    pub enhanced_hellfires: bool,
    /// Visual permission: a client may enable its local
    /// `enhanced_render_distance` preset only while this is set. Carried
    /// to peers as a START/JoinAccept/snapshot flag; it never enters the
    /// authoritative simulation.
    pub allow_enhanced_render_distance: bool,
    /// Gameplay permission: players may select non-Comanche aircraft from
    /// the embedded shared roster. When false, selections are rejected and
    /// every lane spawns the oracle Comanche profile. START-locked through
    /// the roster like loadouts.
    pub allow_aircraft_selection: bool,
    /// Initial gameplay tuning profile. `None` is stock; non-stock profiles
    /// are fixed into START as `modifiers.tuning` under the same capability
    /// rules as a waiting-lobby admin edit.
    pub gameplay_tuning: Option<GameplayTuning>,
    /// Compatibility input retained on creation APIs. Empty and `"modern"`
    /// select the sole supported mode; legacy mode names are rejected.
    pub sync_mode: String,
}

struct Player {
    slot: u8,
    name: String,
    ready: bool,
    /// Whether the player's client is inside the running mission. Seated
    /// players start missions active; `MISSION_EXIT` clears it when the
    /// client unwinds to its menu/lobby shell. A running lobby with zero
    /// mission-active players resets to waiting instead of simulating an
    /// empty world.
    mission_active: bool,
    /// Capability tokens from JOIN — consulted when the lobby's
    /// `enhanced_rockets` setting is enabled or toggled on.
    capabilities: Vec<String>,
    /// Mission bundle hash this player explicitly acknowledged after
    /// download verification. Empty until the first successful
    /// `MISSION_ACK`; READY and START are blocked while it differs from
    /// the lobby's current servable hash.
    mission_sha256: String,
    /// Client-reported mission-sync failure, shown in admin rosters.
    /// Cleared when the mission changes or a valid acknowledgement lands.
    mission_sync_error: Option<String>,
    /// Player-selected preflight stores, locked into START roster entries.
    loadout: Option<proto::LoadoutSelection>,
    /// Player-selected aircraft id (embedded shared roster section),
    /// locked into START roster entries. `None` flies the Comanche.
    aircraft: Option<String>,
    /// Per-join secret echoed back in the client's UDP `UDP_BIND`
    /// datagram; zero when the server has no UDP socket.
    udp_token: u64,
    /// TCP peer address used for join throttles and kick cooldowns.
    peer_ip: IpAddr,
    /// Recent accepted chat messages for per-player flood control.
    chat_times: VecDeque<std::time::Instant>,
    /// Recent mission-bundle transfer requests for download amplification control.
    mission_download_times: VecDeque<std::time::Instant>,
    tx: mpsc::Sender<Frame>,
}

/// One administrator edit batch applied to a waiting lobby. Every field
/// is validated and capability-checked before any field mutates, so a
/// multi-field request cannot half-apply when one edit is invalid.
#[derive(Default)]
pub struct AdminLobbyUpdate {
    pub name: Option<String>,
    pub mode: Option<String>,
    /// `(mission_ref, servable bundle bytes, mission-header type)`.
    pub mission: Option<(String, Vec<u8>, i32)>,
    pub gameplay_tuning: Option<GameplayTuning>,
    /// Respawn/death ruleset edit while `waiting`; locked into START.
    pub death_policy: Option<String>,
    pub enhanced_rockets: Option<bool>,
    pub enhanced_cannon: Option<bool>,
    pub enhanced_hellfires: Option<bool>,
    pub allow_enhanced_render_distance: Option<bool>,
    pub allow_aircraft_selection: Option<bool>,
}

pub struct Lobby {
    pub id: u32,
    /// Administrator-editable while waiting. Behind a mutex because
    /// connected clients and the website receive rename pushes without
    /// dropping the lobby or its sockets.
    name: Mutex<String>,
    /// Administrator-editable while waiting. Kept consistent with the
    /// mission header type by the API layer.
    mode: Mutex<String>,
    /// Header type of the mission bundle currently locked into this lobby.
    /// Custom mission documents can be edited after creation; this value
    /// tracks the frozen servable bundle until a mission swap or restart.
    mission_type: AtomicI32,
    pub min_players: u8,
    pub max_players: u8,
    /// Salted join-password hash: `sha256(salt || password)`.
    pass_salt: Option<String>,
    pass_hash: Option<String>,
    /// Servable mission reference (`retail:<stem>` / `custom:<id>`).
    /// Mutable while `waiting` — `update_mission` swaps it together with
    /// the bundle so admin map changes take effect before START.
    mission_ref: Mutex<String>,
    /// Servable mission bundle (zip). Behind a mutex so `restart` can
    /// swap in a refreshed bundle when the custom mission was edited
    /// after lobby creation.
    mission_bytes: Mutex<Vec<u8>>,
    mission_sha256: Mutex<String>,
    /// Creation-time modifier fields other than the death policy. The death
    /// policy is mutable while waiting, so its authoritative value lives in
    /// the atomic index below; use `modifiers()` for the effective wire set.
    modifiers: Modifiers,
    /// Index into `proto::DEATH_POLICIES`; mutable only while `waiting`.
    death_policy: AtomicU8,
    /// Gameplay/visual enhancement settings (see `NewLobby`). Both are
    /// mutable only while the lobby is `waiting` — `update_enhancements`
    /// rejects once an epoch has started because START fixes them.
    enhanced_rockets: AtomicBool,
    enhanced_cannon: AtomicBool,
    enhanced_hellfires: AtomicBool,
    allow_enhanced_render_distance: AtomicBool,
    allow_aircraft_selection: AtomicBool,
    /// Server-authoritative gameplay tuning profile, fixed into START as
    /// `modifiers.tuning`. `None` is stock. Mutable only while `waiting`;
    /// edits clear every player's ready flag so nobody launches under a
    /// profile they did not see. A non-stock profile requires every joined
    /// player to advertise `CAPABILITY_GAMEPLAY_TUNING`.
    gameplay_tuning: Mutex<Option<GameplayTuning>>,
    running: Mutex<bool>,
    /// Per-source throttling for failed password joins on this lobby.
    join_password_throttle: LoginThrottle,
    /// TCP peer addresses temporarily barred after an administrator kick.
    kicked_until: Mutex<HashMap<IpAddr, std::time::Instant>>,
    /// Wall-clock debrief window between authoritative terminal detection
    /// and the lobby's server-driven reset. Configurable for tests.
    terminal_reset_grace: Mutex<std::time::Duration>,
    /// Monotonically increasing per-lobby epoch counter stamped into every
    /// `START` so clients can distinguish server simulation epochs.
    epoch: AtomicU32,
    players: Mutex<Vec<Option<Player>>>,
    /// Complete lane roster frozen at START. State-sync reconnects need the
    /// original lane ordering even while some seats are temporarily empty;
    /// the live `players` vector alone cannot represent those phantom lanes.
    lane_roster: Mutex<Vec<RosterEntry>>,
    /// slot → bound UDP address for state input/world transport. Entries
    /// are set by `UDP_BIND` and dropped on leave.
    udp_addrs: Mutex<HashMap<u8, SocketAddr>>,
    /// Shared handle to the manager's UDP game socket (None = TCP-only
    /// deployment). Shared with the manager so late binds are visible.
    udp_socket: Arc<RwLock<Option<Arc<UdpSocket>>>>,
    /// Manager-wide snapshot event feed (`/ws/lobbies`).
    events: tokio::sync::broadcast::Sender<serde_json::Value>,
    /// Outbound frames dropped because a player's queue hit
    /// `PLAYER_QUEUE_CAP` — the slow-client backpressure signal.
    outbound_drops: AtomicU64,
    /// Latest epoch health telemetry, deliberately retained after
    /// epoch end so post-run inspection still sees overruns/drop counts.
    epoch_stats: Mutex<Option<GameEpochStats>>,
    /// Latest authoritative player positions for administrative map viewers.
    /// Unlike health telemetry this is live epoch state and is cleared when
    /// the epoch ends.
    player_positions: Mutex<Vec<PlayerPositionTelemetry>>,
    /// Latest authoritative non-player entity states for administrative map
    /// viewers, keyed by oracle object-table slot and merged from the epoch's
    /// delta stream. Dead/removed entries are dropped rather than retained:
    /// the static mission-placement layer already shows where everything
    /// started, so the live layer only represents living objects.
    entities: Mutex<HashMap<u32, EntityTelemetry>>,
    /// Rolling administrative kill feed, newest last. Presentation-only:
    /// entries survive until the next epoch start resets them.
    kill_feed: Mutex<std::collections::VecDeque<crate::game_epoch::KillFeedEntry>>,
    /// Actual per-client state downlink delivery measured at the transport
    /// edge. Cumulative counters survive stats snapshots; rate windows reset
    /// whenever the epoch health snapshot is stored.
    epoch_transport: Mutex<HashMap<u8, ClientTransportMeter>>,
    /// Simulation authority fixed at creation. This is always `"modern"`;
    /// retaining the field keeps snapshots explicit for protocol consumers.
    sync_mode: String,
    /// Running epoch. The epoch thread owns the `Sim`; this handle
    /// is the input/lifecycle channel plus the lane→slot roster frozen at START.
    epoch_handle: Mutex<Option<GameEpoch>>,
    /// Monotone per-lobby epoch lifecycle sequence. Departure and rejoin
    /// messages are emitted by independent socket tasks, so channel arrival
    /// order alone cannot prove which occupant of a lane is current.
    lifecycle_seq: AtomicU64,
    /// Directory containing the retail archives the epoch's `Vfs`
    /// mounts (same resolution the asset vault uses). Shared with the
    /// manager so an asset upload after startup reaches lobbies that
    /// already exist; an empty path means authoritative lobbies cannot
    /// build a sim and fail at START.
    asset_dir: Arc<RwLock<std::path::PathBuf>>,
    /// Epoch construction/execution implementation inherited from the manager.
    epoch_spawner: Arc<EpochSpawner>,
    /// Weak self-reference so `start` can hand the epoch bridge task an
    /// `Arc<Lobby>` for broadcast access without changing its `&self`
    /// signature.
    me: std::sync::Weak<Lobby>,
}

impl Lobby {
    fn has_join_password(&self) -> bool {
        self.pass_hash.is_some()
    }

    /// Build the one-shot proof request for a password-protected lobby.
    /// `join_sha256` commits the client to the exact JOIN frame bytes so a
    /// response cannot be replayed against a different player/lobby request.
    fn join_challenge(&self, join_payload: &[u8]) -> Option<proto::JoinChallenge> {
        self.pass_salt.as_ref().map(|salt| proto::JoinChallenge {
            scheme: proto::JOIN_AUTH_SCHEME.to_string(),
            password_salt: salt.clone(),
            nonce: crate::security::rand_hex(16),
            join_sha256: crate::security::sha256_hex(join_payload),
        })
    }

    fn join_auth_ok(&self, challenge: &proto::JoinChallenge, response: &str) -> bool {
        let Some(pass_hash) = &self.pass_hash else {
            return true;
        };
        let proof_input = format!(
            "{}|{}|{}|{}",
            proto::JOIN_AUTH_SCHEME,
            challenge.nonce,
            challenge.join_sha256,
            pass_hash
        );
        crate::security::ct_eq(
            crate::security::sha256_hex(proof_input.as_bytes()).as_bytes(),
            response.as_bytes(),
        )
    }

    fn check_join_password_throttle(&self, peer_ip: IpAddr) -> Result<(), String> {
        self.join_password_throttle
            .check(peer_ip)
            .map_err(|retry_after| {
                format!("too many bad join passwords; retry in {retry_after} seconds")
            })
    }

    fn record_join_password_failure(&self, peer_ip: IpAddr) {
        self.join_password_throttle.record_failure(peer_ip);
    }

    fn record_join_password_success(&self, peer_ip: IpAddr) {
        self.join_password_throttle.record_success(peer_ip);
    }

    pub fn is_running(&self) -> bool {
        *self.running.lock().unwrap()
    }

    /// Simulation authority for this lobby. State-sync is the sole mode.
    pub fn sync_mode(&self) -> &str {
        &self.sync_mode
    }

    /// Current display name (cloned out from under the rename mutex).
    pub fn name(&self) -> String {
        self.name.lock().unwrap().clone()
    }

    /// Current lobby mode (`coop` or `melee`).
    pub fn mode(&self) -> String {
        self.mode.lock().unwrap().clone()
    }

    /// Current death-policy wire value.
    pub fn death_policy(&self) -> &'static str {
        proto::DEATH_POLICIES
            .get(self.death_policy.load(Ordering::Relaxed) as usize)
            .copied()
            .unwrap_or("manual_respawn")
    }

    /// Effective modifier set with the mutable death-policy setting applied.
    pub fn modifiers(&self) -> Modifiers {
        let mut modifiers = self.modifiers.clone();
        modifiers.death_policy = self.death_policy().to_string();
        modifiers
    }

    /// Mission-header type of the currently servable bundle.
    pub fn mission_type(&self) -> i32 {
        self.mission_type.load(Ordering::Relaxed)
    }

    fn roster_entry(player: &Player, current_mission_sha: &str) -> RosterEntry {
        RosterEntry {
            slot: player.slot,
            name: player.name.clone(),
            ready: player.ready,
            mission_synced: !player.mission_sha256.is_empty() && player.mission_sha256 == current_mission_sha,
            mission_sync_error: player.mission_sync_error.clone(),
            loadout: player.loadout,
            aircraft: player.aircraft.clone(),
        }
    }

    pub fn enhanced_rockets(&self) -> bool {
        self.enhanced_rockets.load(Ordering::Relaxed)
    }

    pub fn enhanced_cannon(&self) -> bool {
        self.enhanced_cannon.load(Ordering::Relaxed)
    }

    pub fn enhanced_hellfires(&self) -> bool {
        self.enhanced_hellfires.load(Ordering::Relaxed)
    }

    pub fn allow_enhanced_render_distance(&self) -> bool {
        self.allow_enhanced_render_distance.load(Ordering::Relaxed)
    }

    pub fn allow_aircraft_selection(&self) -> bool {
        self.allow_aircraft_selection.load(Ordering::Relaxed)
    }

    /// The lobby's effective tuning profile (`None` = stock).
    pub fn gameplay_tuning(&self) -> Option<GameplayTuning> {
        *self.gameplay_tuning.lock().unwrap()
    }

    fn gameplay_tuning_nonstock(&self) -> bool {
        self.gameplay_tuning()
            .is_some_and(|tuning| !tuning.is_stock())
    }

    /// Every seated player must understand the gameplay enhancement —
    /// enforced both when enabling the setting and again at `start()`,
    /// so an incapable client can never be locked into an epoch that
    /// would desync its rocket behavior.
    fn all_players_support_enhanced_rockets(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_ENHANCED_ROCKETS))
    }

    /// Every seated player must understand the cannon fire-control
    /// enhancement for the same deterministic-construction reason as rockets.
    fn all_players_support_enhanced_cannon(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_ENHANCED_CANNON))
    }

    /// Every seated player must understand the fire-and-forget Hellfire
    /// guidance enhancement for the same deterministic-resolution reason as
    /// rockets.
    fn all_players_support_enhanced_hellfires(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_ENHANCED_HELLFIRES))
    }

    /// Every seated player must understand gameplay tuning profiles —
    /// enforced when a non-stock profile is set and again at `start()`,
    /// so an older client can never be locked into an epoch whose START
    /// modifiers it would silently simulate as stock.
    fn all_players_support_gameplay_tuning(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| {
                player
                    .capabilities
                    .iter()
                    .any(|cap| cap == proto::CAPABILITY_GAMEPLAY_TUNING)
            })
    }

    /// Every seated player must understand per-player loadout roster fields
    /// before any selection may be locked into START.
    fn all_players_support_loadout_selection(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| {
                player
                    .capabilities
                    .iter()
                    .any(|cap| cap == proto::CAPABILITY_LOADOUT_SELECTION)
            })
    }

    /// Every seated player must understand the thin-client
    /// protocol. Join is already gated, and `start()` repeats the check
    /// because it is the final point at which protocol-incompatible roster
    /// state can still be rejected without side effects.
    fn all_players_support_multiplayer(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| {
                player
                    .capabilities
                    .iter()
                    .any(|cap| cap == proto::CAPABILITY_MULTIPLAYER)
            })
    }

    fn any_loadout_selected(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .any(|player| player.loadout.is_some())
    }

    /// Every seated player must understand per-player aircraft roster
    /// fields before any selection may be locked into START — same rule
    /// as loadouts: a client that cannot apply the airframe roster would
    /// render and predict the wrong airframes.
    fn all_players_support_aircraft_selection(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .all(|player| {
                player
                    .capabilities
                    .iter()
                    .any(|cap| cap == proto::CAPABILITY_AIRCRAFT_SELECTION)
            })
    }

    fn any_aircraft_selected(&self) -> bool {
        self.players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .any(|player| player.aircraft.is_some())
    }

    /// Apply one administrator edit batch while `waiting`. Validation and
    /// capability checks all complete before the first mutation; after
    /// that point the remaining operations are infallible assignments.
    /// Mission, tuning, and death-policy edits clear ready flags because
    /// every player must reconfirm what will be locked into START. A mission hash edit
    /// additionally invalidates each player's verification ack, which is
    /// the server-side launch gate for both normal and forced starts.
    pub fn apply_admin_update(&self, update: AdminLobbyUpdate) -> Result<(), String> {
        // Hold the lifecycle lock across validation+mutation. A transient
        // is_running check would let START win the race after validation and
        // then observe a mission/name mutation inside the supposedly frozen
        // epoch. Lock order here is the same as `start`: running → roster.
        let running = self.running.lock().unwrap();
        if *running {
            return Err("lobby is running — settings are fixed at START".into());
        }
        if let Some(name) = &update.name {
            validate_lobby_name(name)?;
        }
        if let Some(mode) = &update.mode {
            validate_lobby_mode(mode)?;
        }
        if update.mode.is_some() || update.mission.is_some() {
            let mode = update.mode.clone().unwrap_or_else(|| self.mode());
            let (mission_ref, mission_type) = update
                .mission
                .as_ref()
                .map(|(mission_ref, _, mission_type)| (mission_ref.clone(), *mission_type))
                .unwrap_or_else(|| (self.mission_ref(), self.mission_type()));
            validate_mode_mission_compatibility(&mode, mission_type, &mission_ref)?;
        }
        if let Some(tuning) = &update.gameplay_tuning {
            if !tuning.is_valid() {
                return Err("invalid gameplay tuning profile".into());
            }
        }
        if let Some(death_policy) = &update.death_policy {
            proto::validate_death_policy(death_policy)?;
        }
        let tuning_update = update.gameplay_tuning.map(|tuning| {
            if tuning.is_stock() { None } else { Some(tuning) }
        });
        let mission_update = update.mission.map(|(mission_ref, bytes, mission_type)| {
            let sha = crate::security::sha256_hex(&bytes);
            (mission_ref, bytes, sha, mission_type)
        });

        let mut players = self.players.lock().unwrap();
        if update.enhanced_rockets == Some(true)
            && !players
                .iter()
                .flatten()
                .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_ENHANCED_ROCKETS))
        {
            return Err(
                "cannot enable enhanced_rockets: a joined player lacks the capability".into(),
            );
        }
        if update.enhanced_cannon == Some(true)
            && !players
                .iter()
                .flatten()
                .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_ENHANCED_CANNON))
        {
            return Err(
                "cannot enable enhanced_cannon: a joined player lacks the capability".into(),
            );
        }
        if update.enhanced_hellfires == Some(true)
            && !players
                .iter()
                .flatten()
                .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_ENHANCED_HELLFIRES))
        {
            return Err(
                "cannot enable enhanced_hellfires: a joined player lacks the capability".into(),
            );
        }
        if tuning_update.as_ref().is_some_and(|tuning| tuning.is_some())
            && !players
                .iter()
                .flatten()
                .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_GAMEPLAY_TUNING))
        {
            return Err(
                "cannot set gameplay tuning: a joined player lacks the gameplay_tuning capability"
                    .into(),
            );
        }
        if update.allow_aircraft_selection == Some(true)
            && players
                .iter()
                .flatten()
                .any(|player| player.aircraft.is_some())
            && !players
                .iter()
                .flatten()
                .all(|player| player.capabilities.iter().any(|cap| cap == proto::CAPABILITY_AIRCRAFT_SELECTION))
        {
            return Err(
                "cannot enable aircraft selection: a joined player lacks the capability".into(),
            );
        }

        // Infallible mutation phase: every invalid edit has already been
        // rejected, so a multi-field admin update is atomic with respect
        // to request validation rather than half-applied.
        if let Some(name) = update.name {
            *self.name.lock().unwrap() = name.trim().to_string();
        }
        if let Some(mode) = update.mode {
            *self.mode.lock().unwrap() = mode;
        }
        if let Some((mission_ref, bytes, sha, mission_type)) = mission_update {
            let hash_changed = *self.mission_sha256.lock().unwrap() != sha;
            let ref_changed = *self.mission_ref.lock().unwrap() != mission_ref;
            if hash_changed || ref_changed {
                for player in players.iter_mut().flatten() {
                    player.ready = false;
                    if hash_changed {
                        player.mission_sha256.clear();
                        player.mission_sync_error = None;
                    }
                }
                *self.mission_ref.lock().unwrap() = mission_ref;
                *self.mission_bytes.lock().unwrap() = bytes;
                *self.mission_sha256.lock().unwrap() = sha;
                self.mission_type.store(mission_type, Ordering::Relaxed);
            }
        }
        if let Some(tuning) = tuning_update {
            for player in players.iter_mut().flatten() {
                player.ready = false;
            }
            *self.gameplay_tuning.lock().unwrap() = tuning;
        }
        if let Some(death_policy) = update.death_policy {
            let index = proto::DEATH_POLICIES
                .iter()
                .position(|candidate| *candidate == death_policy)
                .expect("validated death policy") as u8;
            if self.death_policy.swap(index, Ordering::Relaxed) != index {
                for player in players.iter_mut().flatten() {
                    player.ready = false;
                }
            }
        }
        if let Some(enabled) = update.enhanced_rockets {
            self.enhanced_rockets.store(enabled, Ordering::Relaxed);
        }
        if let Some(enabled) = update.enhanced_cannon {
            self.enhanced_cannon.store(enabled, Ordering::Relaxed);
        }
        if let Some(enabled) = update.enhanced_hellfires {
            self.enhanced_hellfires.store(enabled, Ordering::Relaxed);
        }
        if let Some(enabled) = update.allow_enhanced_render_distance {
            self.allow_enhanced_render_distance.store(enabled, Ordering::Relaxed);
        }
        if let Some(enabled) = update.allow_aircraft_selection {
            self.allow_aircraft_selection.store(enabled, Ordering::Relaxed);
            if !enabled {
                // Revoking the permission invalidates every pending
                // selection: START must never lock airframes the lobby no
                // longer allows.
                for player in players.iter_mut().flatten() {
                    player.aircraft = None;
                }
            }
        }
        drop(players);
        drop(running);
        self.broadcast_state();
        self.emit();
        Ok(())
    }

    /// Set the lobby's gameplay tuning profile while `waiting` through
    /// the same atomic admin-update path used by multi-field edits.
    pub fn update_gameplay_tuning(&self, tuning: GameplayTuning) -> Result<(), String> {
        self.apply_admin_update(AdminLobbyUpdate {
            gameplay_tuning: Some(tuning),
            ..Default::default()
        })
    }

    /// Update the lobby's enhancement settings while `waiting` through
    /// the same atomic admin-update path used by multi-field edits.
    pub fn update_enhancements(
        &self,
        enhanced_rockets: Option<bool>,
        enhanced_cannon: Option<bool>,
        allow_enhanced_render_distance: Option<bool>,
        allow_aircraft_selection: Option<bool>,
    ) -> Result<(), String> {
        self.apply_admin_update(AdminLobbyUpdate {
            enhanced_rockets,
            enhanced_cannon,
            allow_enhanced_render_distance,
            allow_aircraft_selection,
            ..Default::default()
        })
    }

    /// Change the lobby's mission while `waiting` through the same atomic
    /// admin-update path used by multi-field edits.
    pub fn update_mission(
        &self,
        mission_ref: String,
        mission_bytes: Vec<u8>,
        mission_type: i32,
    ) -> Result<(), String> {
        self.apply_admin_update(AdminLobbyUpdate {
            mission: Some((mission_ref, mission_bytes, mission_type)),
            ..Default::default()
        })
    }

    /// The lobby's current mission reference (`retail:<stem>` /
    /// `custom:<id>`).
    pub fn mission_ref(&self) -> String {
        self.mission_ref.lock().unwrap().clone()
    }

    /// Snapshot state label: `waiting` | `running`.
    fn state_str(&self) -> &'static str {
        if self.is_running() { "running" } else { "waiting" }
    }

    pub fn player_count(&self) -> usize {
        self.players.lock().unwrap().iter().flatten().count()
    }

    pub fn roster(&self) -> Vec<RosterEntry> {
        let players = self.players.lock().unwrap();
        let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
        players
            .iter()
            .flatten()
            .map(|player| Self::roster_entry(player, &current_mission_sha))
            .collect()
    }

    fn send_to(&self, slot: u8, frame: &Frame) {
        if let Some(Some(seated)) = self.players.lock().unwrap().get(slot as usize) {
            self.deliver(slot, seated, frame);
        }
    }

    fn broadcast(&self, frame: &Frame, except: Option<u8>) {
        for player in self.players.lock().unwrap().iter().flatten() {
            if Some(player.slot) != except {
                self.deliver(player.slot, player, frame);
            }
        }
    }

    fn note_udp_delivery(&self, slot: u8, frame: &Frame, wire_bytes: usize, sent: bool) {
        let mut meters = self.epoch_transport.lock().unwrap();
        let meter = meters
            .entry(slot)
            .or_insert_with(|| ClientTransportMeter::new(slot));
        if sent {
            meter.note_udp_frame(frame, wire_bytes);
        } else {
            meter.stats.udp_send_errors += 1;
        }
    }

    fn note_tcp_delivery(&self, slot: u8, frame: &Frame, queue_depth: usize) {
        let mut meters = self.epoch_transport.lock().unwrap();
        let meter = meters
            .entry(slot)
            .or_insert_with(|| ClientTransportMeter::new(slot));
        meter.note_tcp_frame(frame, frame.payload.len() + 3, queue_depth);
    }

    fn note_tcp_drop(&self, slot: u8) {
        let mut meters = self.epoch_transport.lock().unwrap();
        let meter = meters
            .entry(slot)
            .or_insert_with(|| ClientTransportMeter::new(slot));
        meter.stats.tcp_queue_drops += 1;
    }

    fn note_world_burst(&self, batch: &[WorldStreamStats; 3]) {
        let mut meters = self.epoch_transport.lock().unwrap();
        for meter in meters.values_mut() {
            note_stream_burst(&mut meter.stats.coherent_updates, &batch[0]);
            note_stream_burst(&mut meter.stats.ordnance_priority_updates, &batch[1]);
            note_stream_burst(&mut meter.stats.lane_priority_updates, &batch[2]);
        }
    }

    fn epoch_transport_snapshot(&self) -> Vec<ClientTransportStats> {
        let mut rows: Vec<ClientTransportStats> = self
            .epoch_transport
            .lock()
            .unwrap()
            .values_mut()
            .map(ClientTransportMeter::snapshot_rates)
            .collect();
        rows.sort_by_key(|row| row.slot);
        rows
    }

    fn player_positions_json(&self) -> serde_json::Value {
        serde_json::to_value(self.player_positions.lock().unwrap().clone()).unwrap_or_default()
    }

    /// Store the newest authoritative player-position sample and forward a
    /// lightweight observer event to `/ws/lobbies` viewers. This is separate
    /// from the ordered game-client control stream and may be dropped by the
    /// broadcast channel without any recovery requirement: the next sample
    /// supersedes it.
    fn note_player_positions(&self, tick: u64, positions: Vec<PlayerPositionTelemetry>) {
        *self.player_positions.lock().unwrap() = positions;
        let _ = self.events.send(serde_json::json!({
            "type": "player_positions",
            "lobby_id": self.id,
            "tick": tick,
            "positions": self.player_positions_json(),
        }));
    }

    /// Merged live entity cache as a sorted array for snapshot consumers.
    fn entities_json(&self) -> serde_json::Value {
        let mut entities: Vec<_> = self.entities.lock().unwrap().values().cloned().collect();
        entities.sort_by_key(|entity| entity.id);
        serde_json::to_value(entities).unwrap_or_default()
    }

    /// Rolling kill feed as an array for snapshot consumers.
    fn kill_feed_json(&self) -> serde_json::Value {
        serde_json::to_value(self.kill_feed.lock().unwrap().iter().cloned().collect::<Vec<_>>())
            .unwrap_or_default()
    }

    /// Merge one authoritative entity emission into the cache and forward it
    /// unchanged to `/ws/lobbies` viewers, which apply the same merge. Full
    /// emissions replace state on both sides; delta entries upsert live
    /// objects and remove dead ones. Dropped broadcasts repair at the next
    /// full emission, so this channel needs no recovery of its own.
    fn note_entity_positions(&self, tick: u64, full: bool, entities: Vec<EntityTelemetry>) {
        let payload = serde_json::to_value(&entities).unwrap_or_default();
        {
            let mut cache = self.entities.lock().unwrap();
            if full {
                cache.clear();
            }
            for entity in entities {
                if entity.alive {
                    cache.insert(entity.id, entity);
                } else {
                    cache.remove(&entity.id);
                }
            }
        }
        let _ = self.events.send(serde_json::json!({
            "type": "entity_positions",
            "lobby_id": self.id,
            "tick": tick,
            "full": full,
            "entities": payload,
        }));
    }

    /// Append one epoch kill emission to the rolling feed and forward it to
    /// `/ws/lobbies` viewers. The deque is capped so a mass-casualty fight
    /// cannot grow the snapshot without bound; dropped broadcasts repair at
    /// the next entry because every event carries the full rolling window.
    fn note_kill_feed(&self, entries: Vec<crate::game_epoch::KillFeedEntry>) {
        {
            let mut feed = self.kill_feed.lock().unwrap();
            feed.extend(entries.iter().cloned());
            while feed.len() > 25 {
                feed.pop_front();
            }
        }
        let _ = self.events.send(serde_json::json!({
            "type": "kill_feed",
            "lobby_id": self.id,
            "entries": serde_json::to_value(&entries).unwrap_or_default(),
        }));
    }

    /// One outbound frame to one player. World deltas and input
    /// acknowledgements prefer the player's bound UDP address because they
    /// are latency-sensitive sequence-validated traffic. Everything else is
    /// ordered reliable TCP control-plane traffic.
    fn deliver(&self, slot: u8, player: &Player, frame: &Frame) {
        // World deltas and input acknowledgements are sequence-
        // tolerant state/telemetry: UDP is preferred when bound, but no
        // retransmit redundancy is added because the next update supersedes
        // object transforms and periodic acknowledgements re-send frontiers.
        // A failed datagram send is treated exactly like ordinary loss.
        if frame.ty == ty::WORLD_DELTA || frame.ty == ty::INPUT_ACK {
            if let Some(peer_addr) = self.udp_addrs.lock().unwrap().get(&slot).copied() {
                if let Some(socket) = self.udp_socket.read().unwrap().as_ref().cloned() {
                    let bytes = proto::encode(frame);
                    let sent = socket.try_send_to(&bytes, peer_addr).is_ok();
                    self.note_udp_delivery(slot, frame, bytes.len(), sent);
                    return;
                }
            }
        }
        // Bounded queue: a slow client drops frames instead of stalling
        // the epoch bridge or growing memory. See PLAYER_QUEUE_CAP.
        let transport_accounted = matches!(
            frame.ty,
            ty::WORLD_DELTA | ty::INPUT_ACK | ty::BASELINE_CHUNK
        );
        match player.tx.try_send(frame.clone()) {
            Ok(()) => {
                if transport_accounted {
                    self.note_tcp_delivery(
                        slot,
                        frame,
                        PLAYER_QUEUE_CAP.saturating_sub(player.tx.capacity()),
                    );
                }
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.outbound_drops.fetch_add(1, Ordering::Relaxed);
                if transport_accounted {
                    self.note_tcp_drop(slot);
                }
            }
        }
    }

    /// JSON snapshot for the lobby event feed and player-state pushes.
    pub fn snapshot_json(&self) -> serde_json::Value {
        // Never hold the roster lock while consulting `running`: `start`
        // deliberately locks running → roster, so the inverse order here
        // can deadlock an admin detail poll against a force-start. Snapshot
        // fields are individually current; the aggregate remains the usual
        // best-effort concurrent read rather than a transaction.
        let state = self.state_str();
        let (current_mission_sha, mission_size, roster) = {
            let players = self.players.lock().unwrap();
            let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
            let mission_size = self.mission_bytes.lock().unwrap().len() as u32;
            let roster: Vec<RosterEntry> = players
                .iter()
                .flatten()
                .map(|player| Self::roster_entry(player, &current_mission_sha))
                .collect();
            (current_mission_sha, mission_size, roster)
        };
        serde_json::json!({
            "type": "lobby",
            "lobby_id": self.id,
            "name": self.name(),
            "mode": self.mode(),
            "state": state,
            "min_players": self.min_players,
            "max_players": self.max_players,
            "password": self.pass_hash.is_some(),
            "mission_ref": self.mission_ref(),
            "mission_sha256": current_mission_sha,
            "mission_size": mission_size,
            "roster": roster,
            "positions": self.player_positions_json(),
            "entities": self.entities_json(),
            "kill_feed": self.kill_feed_json(),
            "outbound_drops": self.outbound_drops.load(Ordering::Relaxed),
            "modern_stats": self
                .epoch_stats
                .lock()
                .unwrap()
                .clone()
                .map(|stats| serde_json::to_value(stats).unwrap_or_default()),
            "enhanced_rockets": self.enhanced_rockets(),
            "enhanced_cannon": self.enhanced_cannon(),
            "enhanced_hellfires": self.enhanced_hellfires(),
            "allow_enhanced_render_distance": self.allow_enhanced_render_distance(),
            "allow_aircraft_selection": self.allow_aircraft_selection(),
            "gameplay_tuning": self
                .gameplay_tuning()
                .map(|tuning| gameplay_tuning_to_json(&tuning)),
            "death_policy": self.death_policy(),
            "sync_mode": self.sync_mode,
        })
    }

    fn emit(&self) {
        let _ = self.events.send(self.snapshot_json());
    }

    /// Assign a slot and register the player channel. Password-protected
    /// lobbies require `password_authenticated` from the connection-layer
    /// nonce handshake; JOIN frames never carry the password itself.
    fn join(
        &self,
        req: &JoinRequest,
        tx: mpsc::Sender<Frame>,
        peer_ip: IpAddr,
        password_authenticated: bool,
    ) -> Result<JoinAccept, String> {
        if req.version != proto::PROTO_VERSION {
            return Err(format!("protocol version {} unsupported (server speaks {})", req.version, proto::PROTO_VERSION));
        }
        validate_player_name(&req.player_name)?;
        if req.password.len() > 128 {
            return Err("join password is too long".into());
        }
        if req.capabilities.len() > 32
            || req
                .capabilities
                .iter()
                .any(|capability| capability.len() > 64 || capability.chars().any(|ch| ch.is_control() || ch.is_whitespace()))
        {
            return Err("invalid capability list".into());
        }
        let now = std::time::Instant::now();
        {
            let mut kicked_until = self.kicked_until.lock().unwrap();
            kicked_until.retain(|_, until| *until > now);
            if kicked_until.contains_key(&peer_ip) {
                return Err("kicked players must wait before rejoining".into());
            }
        }
        if self.has_join_password() && !password_authenticated {
            return Err("join challenge authentication required".into());
        }
        // Capability gate: an enhanced-rocket lobby fixes the option into
        // every peer's START modifiers, so a client that cannot apply it
        // would simulate stock rockets beside enhanced peers — reject at
        // the door rather than discover the desync at tick 0.
        if self.enhanced_rockets()
            && !req
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_ENHANCED_ROCKETS)
        {
            return Err(format!(
                "lobby requires the {} capability",
                proto::CAPABILITY_ENHANCED_ROCKETS
            ));
        }
        // Same capability gate for the deterministic cannon fire-control
        // enhancement.
        if self.enhanced_cannon()
            && !req
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_ENHANCED_CANNON)
        {
            return Err(format!(
                "lobby requires the {} capability",
                proto::CAPABILITY_ENHANCED_CANNON
            ));
        }
        // Same capability gate for the deterministic fire-and-forget
        // Hellfire guidance enhancement.
        if self.enhanced_hellfires()
            && !req
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_ENHANCED_HELLFIRES)
        {
            return Err(format!(
                "lobby requires the {} capability",
                proto::CAPABILITY_ENHANCED_HELLFIRES
            ));
        }
        // Same gate for a non-stock tuning profile: START locks
        // `modifiers.tuning` for every peer, so a client that predates the
        // profile format would silently simulate stock beside tuned peers.
        if self.gameplay_tuning_nonstock()
            && !req
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_GAMEPLAY_TUNING)
        {
            return Err(format!(
                "lobby requires the {} capability",
                proto::CAPABILITY_GAMEPLAY_TUNING
            ));
        }
        // A roster carrying any selected loadout fixes those stores into
        // START. New joiners must understand the roster extension before
        // they can sit in that lobby.
        if self.any_loadout_selected()
            && !req
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_LOADOUT_SELECTION)
        {
            return Err(format!(
                "lobby requires the {} capability",
                proto::CAPABILITY_LOADOUT_SELECTION
            ));
        }
        // Same gate for aircraft selections already seated in the roster:
        // the joiner must render and predict the locked airframes.
        if self.any_aircraft_selected()
            && !req
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_AIRCRAFT_SELECTION)
        {
            return Err(format!(
                "lobby requires the {} capability",
                proto::CAPABILITY_AIRCRAFT_SELECTION
            ));
        }
        // Mission synchronization is not optional in either stock or
        // enhanced lobbies. A pre-sync client can be seated but can never
        // acknowledge the bundle hash, which wedges READY/START for the
        // whole roster; reject it explicitly at the door instead.
        if !req
            .capabilities
            .iter()
            .any(|cap| cap == proto::CAPABILITY_MISSION_SYNC)
        {
            return Err(format!(
                "client lacks the {} capability (update the game client)",
                proto::CAPABILITY_MISSION_SYNC
            ));
        }
        // Thin-client multiplayer is mandatory; incompatible clients
        // are rejected explicitly rather than seated in a degraded mode.
        if !req
            .capabilities
            .iter()
            .any(|cap| cap == proto::CAPABILITY_MULTIPLAYER)
        {
            return Err(format!(
                "client lacks the {} capability (thin-client multiplayer is required)",
                proto::CAPABILITY_MULTIPLAYER
            ));
        }
        if req.codec_version != proto::CODEC_VERSION {
            return Err(format!(
                "codec version {} unsupported (server speaks {})",
                req.codec_version, proto::CODEC_VERSION
            ));
        }
        let mut players = self.players.lock().unwrap();
        let slot = players
            .iter()
            .take(self.max_players as usize)
            .position(Option::is_none)
            .ok_or_else(|| "lobby full".to_string())? as u8;
        let rejoin_epoch = if self.is_running() {
            let epoch_state = self
                .epoch_handle
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| "epoch is restarting".to_string())?;
            if !epoch_state.lane_slots.contains(&slot) {
                return Err("mission has no vacant player lane".into());
            }
            Some(epoch_state)
        } else {
            None
        };
        // Per-join UDP secret: echoed in JoinAccept and required back in
        // the first UDP_BIND datagram before the address is trusted.
        let udp_token = if self.udp_socket.read().unwrap().is_some() {
            u64::from_str_radix(&crate::security::rand_hex(8), 16).unwrap_or(0)
        } else {
            0
        };
        let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
        let offered_mission_sha = req.mission_sha256.to_ascii_lowercase();
        let player_name = req.player_name.trim().to_string();
        players[slot as usize] = Some(Player {
            slot,
            name: player_name.clone(),
            ready: false,
            mission_active: false,
            capabilities: req.capabilities.clone(),
            // A matching JOIN hash is the client's pre-verification claim;
            // it still must be the exact current bundle hash before READY.
            mission_sha256: if offered_mission_sha == current_mission_sha { offered_mission_sha } else { String::new() },
            mission_sync_error: None,
            loadout: None,
            aircraft: None,
            udp_token,
            peer_ip,
            chat_times: VecDeque::new(),
            mission_download_times: VecDeque::new(),
            tx,
        });
        crate::logging::log(&format!(
            "lobby {:?} (#{}): player {:?} connected (slot {})",
            self.name(), self.id, player_name, slot
        ));
        let roster: Vec<RosterEntry> = players
            .iter()
            .flatten()
            .map(|player| Self::roster_entry(player, &current_mission_sha))
            .collect();
        drop(players);
        if let Some(epoch_state) = rejoin_epoch {
            // Transport sequence spaces belong to a connection occupant, not
            // the persistent helicopter lane. Reset them before the client can
            // receive START and submit its first sequence-1 records. The
            // lifecycle token is allocated here, after the vacating departure
            // freed this seat, so even cross-task channel reordering cannot
            // allow that older departure to neutralize this new occupant.
            let lifecycle_seq = self.lifecycle_seq.fetch_add(1, Ordering::Relaxed) + 1;
            epoch_state.mark_rejoined(slot, lifecycle_seq);
        }
        let accept = JoinAccept {
            slot,
            lobby_id: self.id,
            lobby_name: self.name(),
            mode: self.mode(),
            state: self.state_str().into(),
            min_players: self.min_players,
            max_players: self.max_players,
            mission_ref: self.mission_ref(),
            mission_sha256: self.mission_sha256.lock().unwrap().clone(),
            mission_size: self.mission_bytes.lock().unwrap().len() as u32,
            modifiers: self.modifiers_value(),
            roster,
            enhanced_rockets: self.enhanced_rockets(),
            enhanced_cannon: self.enhanced_cannon(),
            enhanced_hellfires: self.enhanced_hellfires(),
            allow_enhanced_render_distance: self.allow_enhanced_render_distance(),
            allow_aircraft_selection: self.allow_aircraft_selection(),
            udp_port: self
                .udp_socket
                .read()
                .unwrap()
                .as_ref()
                .and_then(|socket| socket.local_addr().ok())
                .map(|addr| addr.port()),
            udp_token: (udp_token != 0).then_some(udp_token),
            sync_mode: self.sync_mode.clone(),
            codec_version: proto::CODEC_VERSION,
        };
        self.broadcast_state();
        self.emit();
        Ok(accept)
    }

    /// The lobby's modifier set as it appears on the wire (JOIN_ACCEPT and
    /// START): the stored `Modifiers` plus the enhancement keys injected
    /// into `custom_flags`. `enhanced_rockets` and `enhanced_cannon` are
    /// the carriers every peer resolves identically before tick 0 — the
    /// lobby settings are authoritative and overwrite any conflicting values
    /// an admin left in `modifiers.custom_flags` at creation.
    fn modifiers_value(&self) -> serde_json::Value {
        let mut modifiers_json = serde_json::to_value(self.modifiers()).unwrap_or_default();
        let flags = modifiers_json
            .as_object_mut()
            .map(|obj| {
                obj.entry("custom_flags")
                    .or_insert_with(|| serde_json::json!({}))
            })
            .and_then(|flags_value| flags_value.as_object_mut());
        if let Some(flags) = flags {
            flags.insert(
                "enhanced_rockets".to_string(),
                serde_json::json!(self.enhanced_rockets()),
            );
            flags.insert(
                "enhanced_cannon".to_string(),
                serde_json::json!(self.enhanced_cannon()),
            );
            flags.insert(
                "enhanced_hellfires".to_string(),
                serde_json::json!(self.enhanced_hellfires()),
            );
        }
        // The gameplay tuning profile rides at the top level of the
        // modifiers object (`modifiers.tuning`), present only when the
        // lobby's effective profile is non-stock — stock lobbies emit no
        // key so pre-capability clients are unaffected.
        if let Some(tuning) = self.gameplay_tuning() {
            if let Some(obj) = modifiers_json.as_object_mut() {
                obj.insert("tuning".to_string(), gameplay_tuning_to_json(&tuning));
            }
        }
        modifiers_json
    }

    fn broadcast_state(&self) {
        // Copy mutex-backed fields before building the struct. Temporary
        // guards inside a struct expression live until the whole expression
        // finishes, so roster construction would otherwise re-enter the
        // mission-hash mutex while its temporary guard was still held.
        let mission_sha256 = self.mission_sha256.lock().unwrap().clone();
        let mission_size = self.mission_bytes.lock().unwrap().len() as u32;
        let roster = self.roster();
        let gameplay_tuning = self.gameplay_tuning().map(|tuning| gameplay_tuning_to_json(&tuning));
        let snap = proto::LobbySnapshot {
            lobby_id: self.id,
            name: self.name(),
            state: self.state_str().to_string(),
            mission_ref: self.mission_ref(),
            mission_sha256,
            mission_size,
            roster,
            enhanced_rockets: self.enhanced_rockets(),
            enhanced_cannon: self.enhanced_cannon(),
            enhanced_hellfires: self.enhanced_hellfires(),
            allow_enhanced_render_distance: self.allow_enhanced_render_distance(),
            allow_aircraft_selection: self.allow_aircraft_selection(),
            gameplay_tuning,
            death_policy: self.death_policy().to_string(),
            sync_mode: self.sync_mode.clone(),
        };
        self.broadcast(&Frame::json(ty::LOBBY_STATE, &snap), None);
    }

    fn leave(&self, slot: u8) {
        self.udp_addrs.lock().unwrap().remove(&slot);
        // The epoch contract is deliberately non-blocking: the departed
        // lane is neutralized inside the server sim but world projection,
        // baseline refresh, and other players' ticks continue without a
        // departure boundary negotiation.
        if let Some(epoch) = self.epoch_handle.lock().unwrap().clone() {
            if epoch.lane_slots.contains(&slot) {
                // Allocate the lifecycle token before the seat is emptied. A
                // replacement join can only happen after that removal, so its
                // token is necessarily newer even if the two producers' epoch
                // messages overtake one another in the shared input channel.
                let lifecycle_seq = self.lifecycle_seq.fetch_add(1, Ordering::Relaxed) + 1;
                epoch.mark_departed(slot, lifecycle_seq);
            }
        }
        let removed = self.players.lock().unwrap()[slot as usize].take();
        if let Some(player) = removed {
            crate::logging::log(&format!(
                "lobby {:?} (#{}): player {:?} left (slot {})",
                self.name(), self.id, player.name, slot
            ));
            self.broadcast(&Frame { ty: ty::PEER_LEFT, payload: vec![slot] }, Some(slot));
            self.broadcast_state();
            self.emit();
            // A running lobby whose last player leaves returns to waiting so
            // the lobby can be rejoined and restarted.
            if self.player_count() == 0 && self.is_running() {
                crate::logging::log(&format!(
                    "lobby {:?} (#{}) emptied while running — back to waiting",
                    self.name(), self.id
                ));
                self.reset_to_waiting(None);
            }
        }
    }

    /// Record that one player's client unwound from the mission back to its
    /// menu/lobby shell. A running lobby whose seated players have all exited
    /// resets to waiting: nobody is flying, so the epoch would otherwise
    /// simulate an empty world until the terminal trigger or a crash sweep.
    pub fn note_mission_exit(&self, slot: u8) {
        let abandoned = {
            let mut players = self.players.lock().unwrap();
            if let Some(player) = players.get_mut(slot as usize).and_then(|seat| seat.as_mut()) {
                player.mission_active = false;
            }
            let seated: Vec<bool> = players.iter().flatten().map(|player| player.mission_active).collect();
            !seated.is_empty() && seated.iter().all(|active| !active)
        };
        if abandoned && self.is_running() {
            crate::logging::log(&format!(
                "lobby {:?} (#{}): every player exited the mission — back to waiting",
                self.name(), self.id
            ));
            self.reset_to_waiting(None);
        }
    }

    /// Kick a player (admin action). The kicked client's connection closes
    /// when it reads the KICKED frame, and the source address receives a
    /// short rejoin cooldown so kick is meaningful moderation rather than a
    /// one-round-trip inconvenience.
    pub fn kick(&self, slot: u8) -> bool {
        let occupant = self
            .players
            .lock()
            .unwrap()
            .get(slot as usize)
            .and_then(|slot_state| slot_state.as_ref())
            .map(|player| (player.name.clone(), player.peer_ip));
        let Some((name, peer_ip)) = occupant else {
            return false;
        };
        self.kicked_until
            .lock()
            .unwrap()
            .insert(peer_ip, std::time::Instant::now() + KICK_REJOIN_COOLDOWN);
        crate::logging::log(&format!(
            "lobby {:?} (#{}): player {:?} kicked (slot {})",
            self.name(), self.id, name, slot
        ));
        self.send_to(slot, &Frame { ty: ty::KICKED, payload: vec![slot] });
        self.leave(slot);
        true
    }

    /// Start the server simulation epoch when enough players are ready (or
    /// via admin). Returns `Err` when the ready threshold is unmet. The
    /// `START` packet stamps a fresh epoch and the servable mission hash so
    /// clients can verify they loaded the same bundle before tick 0.
    pub fn start(&self) -> Result<(), String> {
        let start_roster;
        {
            let mut running = self.running.lock().unwrap();
            if *running {
                return Err("already running".into());
            }
            // Last-line capability check: never START an epoch an
            // incapable peer would simulate differently — the setting
            // could have raced a join, or been force-set through a path
            // that skipped `update_enhancements`.
            if self.enhanced_rockets() && !self.all_players_support_enhanced_rockets() {
                return Err(
                    "cannot start: a joined player lacks the enhanced_rockets capability".into(),
                );
            }
            if self.enhanced_cannon() && !self.all_players_support_enhanced_cannon() {
                return Err(
                    "cannot start: a joined player lacks the enhanced_cannon capability".into(),
                );
            }
            if self.enhanced_hellfires() && !self.all_players_support_enhanced_hellfires() {
                return Err(
                    "cannot start: a joined player lacks the enhanced_hellfires capability".into(),
                );
            }
            if self.gameplay_tuning_nonstock() && !self.all_players_support_gameplay_tuning() {
                return Err(
                    "cannot start: a joined player lacks the gameplay_tuning capability".into(),
                );
            }
            if self.any_loadout_selected() && !self.all_players_support_loadout_selection() {
                return Err(
                    "cannot start: a joined player lacks the loadout_selection capability".into(),
                );
            }
            if self.any_aircraft_selected() && !self.all_players_support_aircraft_selection() {
                return Err(
                    "cannot start: a joined player lacks the aircraft_selection capability".into(),
                );
            }
            if !self.all_players_support_multiplayer() {
                return Err(format!(
                    "cannot start: a joined player lacks the {} capability",
                    proto::CAPABILITY_MULTIPLAYER
                ));
            }
            // Bundle agreement is a hard launch gate even for the admin
            // force-start path: a peer that has not acknowledged the exact
            // current mission hash must never be launched on stale assets.
            let players = self.players.lock().unwrap();
            let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
            let unsynced = players
                .iter()
                .flatten()
                .find(|player| player.mission_sha256 != current_mission_sha)
                .map(|player| player.name.clone());
            if let Some(name) = unsynced {
                return Err(format!(
                    "cannot start: player {name:?} has not verified the current mission bundle"
                ));
            }
            start_roster = players
                .iter()
                .flatten()
                .map(|player| Self::roster_entry(player, &current_mission_sha))
                .collect::<Vec<_>>();
            *running = true;
        }
        *self.lane_roster.lock().unwrap() = start_roster.clone();
        let epoch = self.epoch.fetch_add(1, Ordering::Relaxed);
        crate::logging::log(&format!("lobby {:?} (#{}): started (epoch {})", self.name(), self.id, epoch));
        let frame = Frame::json(
            ty::START,
            &serde_json::json!({
                "tick": 0,
                "epoch": epoch,
                "mission_sha256": self.mission_sha256.lock().unwrap().clone(),
                "modifiers": self.modifiers_value(),
                "roster": start_roster,
                "allow_enhanced_render_distance": self.allow_enhanced_render_distance(),
                "allow_aircraft_selection": self.allow_aircraft_selection(),
                "sync_mode": self.sync_mode,
            }),
        );
        self.broadcast(&frame, None);
        // The initial key baseline must not race ahead of START on a
        // player's ordered TCP queue. Epoch construction therefore
        // begins immediately after the START broadcast is enqueued; world
        // deltas still arrive over the epoch bridge as they are produced.
        self.start_epoch(epoch);
        self.broadcast_state();
        self.emit();
        Ok(())
    }

    /// Send the in-progress epoch START to one reseated player. Unlike
    /// a fresh start this is targeted: healthy clients must not reset their
    /// replicas, while the rejoining thin client needs the complete frozen
    /// lane roster to derive the same lane index the server retained for its
    /// slot. The client repairs world state through the ordinary missing-
    /// baseline resync path after receiving this frame.
    pub(super) fn send_rejoin_start(&self, slot: u8) -> Result<(), String> {
        if !self.is_running() {
            return Err("no mission is running".into());
        }
        let epoch_state = self
            .epoch_handle
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "epoch is not available".to_string())?;
        if !epoch_state.lane_slots.contains(&slot) {
            return Err("slot has no lane in the running mission".into());
        }
        let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
        let player_name = {
            let players = self.players.lock().unwrap();
            let player = players
                .get(slot as usize)
                .and_then(Option::as_ref)
                .ok_or_else(|| "player is not seated".to_string())?;
            if player.mission_sha256 != current_mission_sha {
                return Err("player has not verified the current mission bundle".into());
            }
            player.name.clone()
        };
        let mut roster = self.lane_roster.lock().unwrap().clone();
        if roster.is_empty() {
            return Err("lane roster is unavailable".into());
        }
        let entry = roster
            .iter_mut()
            .find(|entry| entry.slot == slot)
            .ok_or_else(|| "rejoined slot is absent from the frozen lane roster".to_string())?;
        entry.name = player_name;
        entry.ready = true;
        entry.mission_synced = true;
        entry.mission_sync_error = None;
        let frame = Frame::json(
            ty::START,
            &serde_json::json!({
                "tick": epoch_state.current_tick(),
                "epoch": epoch_state.epoch,
                "mission_sha256": current_mission_sha,
                "modifiers": self.modifiers_value(),
                "roster": roster,
                "allow_enhanced_render_distance": self.allow_enhanced_render_distance(),
                "allow_aircraft_selection": self.allow_aircraft_selection(),
                "sync_mode": self.sync_mode,
                "rejoin": true,
            }),
        );
        self.send_to(slot, &frame);
        crate::logging::log(&format!(
            "lobby {:?} (#{}): slot {} rejoined running epoch {} at tick {}",
            self.name(),
            self.id,
            slot,
            epoch_state.epoch,
            epoch_state.current_tick()
        ));
        Ok(())
    }

    /// Spawn the epoch thread and its baseline/delta bridge. The
    /// simulation build is shared with client/server construction parity
    /// coverage while the emitted wire contract is the `0x40..=0x45`
    /// frame family.
    fn start_epoch(&self, epoch: u32) {
        let Some(me) = self.me.upgrade() else {
            crate::logging::log(&format!(
                "lobby {:?} (#{}) : epoch spawn failed — no self reference",
                self.name(), self.id
            ));
            return;
        };
        let lane_slots: Vec<u8> = {
            let mut players = self.players.lock().unwrap();
            for player in players.iter_mut().flatten() {
                player.mission_active = true;
            }
            players
                .iter()
                .enumerate()
                .filter_map(|(slot, player)| player.as_ref().map(|_| slot as u8))
                .collect()
        };
        let lane_loadouts: Vec<Option<cg_mission::LoadoutStores>> = self
            .players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .map(|player| {
                player.loadout.map(|selection| cg_mission::LoadoutStores {
                    rockets: selection.rockets,
                    stingers: selection.stingers,
                    hellfires: selection.hellfires,
                    show_efams: selection.show_efams,
                })
            })
            .collect();
        // Per-lane airframes resolved against the embedded shared roster.
        // The permission flag gates whether selections apply at all; an
        // unresolvable or absent id falls back to the roster Comanche
        // rather than the oracle baseline, so gameplay-only aircraft tuning
        // (including the every-tick cannon solution) applies on unselected
        // lanes too. Selection-time validation already rejects unknown ids;
        // this is defense in depth for a roster that changed under a locked
        // selection.
        let allow_aircraft = self.allow_aircraft_selection();
        // Per-lane platform resolution in one shared id namespace:
        // aircraft-roster keys resolve first so any overlap keeps the
        // legacy interpretation, then the driveable ground roster.
        let lane_platforms: Vec<cg_core::PlayerPlatform> = self
            .players
            .lock()
            .unwrap()
            .iter()
            .flatten()
            .map(|player| lane_player_platform(allow_aircraft, player.aircraft.as_deref()))
            .collect();
        let lane_vehicles: Vec<cg_core::VehicleProfile> = lane_platforms
            .iter()
            .map(|platform| platform.aircraft_or_comanche())
            .collect();
        let modifiers: Modifiers = serde_json::from_value(self.modifiers_value())
            .unwrap_or_else(|_| self.modifiers());
        let player_count = lane_slots.len();
        let options = epoch_assets::options_from_modifiers(
            &modifiers,
            self.gameplay_tuning(),
            player_count,
            self.enhanced_rockets(),
            self.enhanced_cannon(),
            self.enhanced_hellfires(),
        );
        let config = EpochAssetConfig {
            asset_dir: self.asset_dir.read().unwrap().clone(),
            mission_bytes: self.mission_bytes.lock().unwrap().clone(),
            mission_ref: self.mission_ref(),
            epoch,
            lane_slots: lane_slots.clone(),
            lane_loadouts,
            lane_vehicles,
            lane_platforms,
            options,
            ammo_multiplier: modifiers.ammo_multiplier,
            death_policy: modifiers.death_policy.clone(),
        };
        self.epoch_transport.lock().unwrap().clear();
        self.player_positions.lock().unwrap().clear();
        self.entities.lock().unwrap().clear();
        self.kill_feed.lock().unwrap().clear();
        let (epoch_handle, mut events) = (self.epoch_spawner)(config);
        *self.epoch_handle.lock().unwrap() = Some(epoch_handle);
        crate::logging::log(&format!(
            "lobby {:?} (#{}) : epoch {} started for {} lane(s)",
            self.name(), self.id, epoch, player_count
        ));
        tokio::spawn(async move {
            let mut terminal_reset_started = false;
            while let Some(event) = events.recv().await {
                match event {
                    GameEpochEvent::InputAck { slot, ack } => {
                        let payload = cg_netproto::encode_input_ack(&ack);
                        me.send_to(slot, &Frame { ty: ty::INPUT_ACK, payload });
                    }
                    GameEpochEvent::Baseline { slot, chunks } => {
                        // Baselines are reliable TCP control-plane state even
                        // when the client has a UDP binding. They are already
                        // chunked, so the bridge does not repack or reorder them.
                        for chunk in chunks {
                            let frame = Frame {
                                ty: ty::BASELINE_CHUNK,
                                payload: cg_netproto::encode_baseline_chunk(&chunk),
                            };
                            match slot {
                                Some(target) => me.send_to(target, &frame),
                                None => me.broadcast(&frame, None),
                            }
                        }
                    }
                    GameEpochEvent::WorldDeltaPackets(packets) => {
                        let mut batch: [WorldStreamStats; 3] = std::array::from_fn(|_| WorldStreamStats::default());
                        for packet in packets {
                            if let Ok(payload) = cg_netproto::encode_world_delta(&packet) {
                                let wire_bytes = payload.len() + 3;
                                let stream_index = if packet.flags & cg_netproto::WORLD_DELTA_FLAG_ORDNANCE_PRIORITY != 0 {
                                    1
                                } else if packet.flags & cg_netproto::WORLD_DELTA_FLAG_LANE_PRIORITY != 0 {
                                    2
                                } else {
                                    0
                                };
                                let stream = &mut batch[stream_index];
                                stream.packets += 1;
                                stream.bytes += wire_bytes as u64;
                                stream.event_copies += packet.events.len() as u64;
                                stream.event_bytes += packet.events.iter().map(cg_netproto::event_encoded_len).sum::<usize>() as u64;
                                if packet.flags & cg_netproto::WORLD_DELTA_FLAG_CONTINUATION != 0 {
                                    stream.continuation_packets += 1;
                                    stream.continuation_bytes += wire_bytes as u64;
                                }
                                me.broadcast(
                                    &Frame { ty: ty::WORLD_DELTA, payload },
                                    None,
                                );
                            }
                        }
                        me.note_world_burst(&batch);
                    }
                    GameEpochEvent::PlayerPositions { epoch, tick, positions } => {
                        let current_epoch = me
                            .epoch_handle
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|epoch_state| epoch_state.epoch == epoch);
                        if current_epoch {
                            me.note_player_positions(tick, positions);
                        }
                    }
                    GameEpochEvent::EntityPositions { epoch, tick, full, entities } => {
                        let current_epoch = me
                            .epoch_handle
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|epoch_state| epoch_state.epoch == epoch);
                        if current_epoch {
                            me.note_entity_positions(tick, full, entities);
                        }
                    }
                    GameEpochEvent::Terminal { epoch, tick, mission_state } => {
                        // The epoch emits this once as soon as the authoritative
                        // end latch appears, independent of whether a particular
                        // world datagram survives the bounded bridge queue.
                        if !terminal_reset_started {
                            terminal_reset_started = true;
                            let lobby = me.clone();
                            let grace = *me.terminal_reset_grace.lock().unwrap();
                            tokio::spawn(async move {
                                tokio::time::sleep(grace).await;
                                // Admin reset/stop or a fast rematch must not be
                                // overwritten by a stale terminal timer.
                                let same_epoch = lobby
                                    .epoch_handle
                                    .lock()
                                    .unwrap()
                                    .as_ref()
                                    .is_some_and(|epoch_state| epoch_state.epoch == epoch);
                                if same_epoch {
                                    lobby.broadcast(
                                        &Frame::json(
                                            ty::MISSION_RESULT,
                                            &serde_json::json!({"tick": tick, "state": mission_state}),
                                        ),
                                        None,
                                    );
                                    lobby.reset_to_waiting(None);
                                }
                            });
                        }
                    }
                    GameEpochEvent::KillFeed { epoch, tick: _, entries } => {
                        let current_epoch = me
                            .epoch_handle
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|epoch_state| epoch_state.epoch == epoch);
                        if current_epoch {
                            me.note_kill_feed(entries);
                        }
                    }
                    GameEpochEvent::Idle { epoch, tick } => {
                        // No debrief grace here: abandonment means nobody is
                        // watching a result, so the lobby resets immediately.
                        let same_epoch = me
                            .epoch_handle
                            .lock()
                            .unwrap()
                            .as_ref()
                            .is_some_and(|epoch_state| epoch_state.epoch == epoch);
                        if same_epoch {
                            crate::logging::log(&format!(
                                "lobby {:?} (#{}) : epoch {epoch} idle at tick {tick} — no lane input, back to waiting",
                                me.name(), me.id
                            ));
                            me.reset_to_waiting(None);
                        }
                    }
                    GameEpochEvent::Stats(stats) => {
                        let mut stats = stats;
                        stats.transport_clients = me.epoch_transport_snapshot();
                        let client_summary = stats
                            .transport_clients
                            .iter()
                            .map(|client| {
                                format!(
                                    "s{}:{:.0}B/s/{:.0}pps",
                                    client.slot,
                                    client.udp_bytes_per_second + client.tcp_bytes_per_second,
                                    client.udp_packets_per_second,
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(",");
                        crate::logging::log(&format!(
                            "epoch stats tick={} overruns={} max_step_us={} input_drops={} pending_inputs={} outbound_drops={} resyncs={} update_seq={} coherent={}p/{}B ord={}p/{}B lane={}p/{}B acks={} baseline={}c/{}B clients=[{}]",
                            stats.tick,
                            stats.tick_overruns,
                            stats.max_step_micros,
                            stats.input_drops,
                            stats.pending_inputs,
                            stats.outbound_drops,
                            stats.resync_requests,
                            stats.update_seq,
                            stats.coherent_updates.packets,
                            stats.coherent_updates.bytes,
                            stats.ordnance_priority_updates.packets,
                            stats.ordnance_priority_updates.bytes,
                            stats.lane_priority_updates.packets,
                            stats.lane_priority_updates.bytes,
                            stats.input_acks_sent,
                            stats.baseline_chunks,
                            stats.baseline_bytes,
                            client_summary,
                        ));
                        *me.epoch_stats.lock().unwrap() = Some(stats);
                    }
                    GameEpochEvent::Failed(error) => {
                        crate::logging::log(&format!(
                            "lobby {:?} (#{}) : epoch failed: {error}",
                            me.name(), me.id
                        ));
                        *me.epoch_handle.lock().unwrap() = None;
                        me.broadcast(
                            &Frame::json(
                                ty::CLOSE,
                                &serde_json::json!({"message": format!("epoch sim failed: {error}")}),
                            ),
                            None,
                        );
                        me.reset_to_waiting(None);
                    }
                }
            }
        });
    }

    /// Route one state input payload to the epoch. Frame shape and codec
    /// version are validated at the transport edge; malformed payloads are
    /// counted as invalid input but never mutate per-lane input state.
    pub(super) fn handle_input(&self, slot: u8, payload: &[u8]) {
        if let Some(epoch) = self.epoch_handle.lock().unwrap().clone() {
            if !epoch.lane_slots.contains(&slot) {
                return;
            }
            match cg_netproto::decode_input(payload) {
                Ok(input) => epoch.submit_input(slot, input),
                Err(_) => epoch.note_invalid_input(slot),
            }
        }
    }

    /// Route a baseline acknowledgement. Epoch validation happens on the
    /// epoch thread, where the current epoch value is authoritative.
    pub(super) fn handle_baseline_ack(&self, slot: u8, payload: &[u8]) {
        if let Ok(ack) = cg_netproto::decode_baseline_ack(payload) {
            if let Some(epoch) = self.epoch_handle.lock().unwrap().clone() {
                if epoch.lane_slots.contains(&slot) {
                    epoch.note_baseline_ack(slot, ack);
                }
            }
        }
    }

    /// Route a client resync request. The server responds with the current
    /// epoch's fresh baseline even when the request carries a stale epoch:
    /// replacing state is the only safe interpretation of mismatched state.
    pub(super) fn handle_resync_req(&self, slot: u8, payload: &[u8]) {
        if let Ok(request) = cg_netproto::decode_resync_request(payload) {
            if let Some(epoch) = self.epoch_handle.lock().unwrap().clone() {
                if epoch.lane_slots.contains(&slot) {
                    epoch.request_resync(slot, request);
                }
            }
        }
    }

    /// Return the lobby to the waiting state (admin stop). Connected
    /// players stay joined and are notified via a state push.
    pub fn stop(&self) {
        {
            let mut running = self.running.lock().unwrap();
            if !*running {
                return;
            }
            *running = false;
        }
        if let Some(epoch) = self.epoch_handle.lock().unwrap().take() {
            epoch.stop();
        }
        self.player_positions.lock().unwrap().clear();
        self.entities.lock().unwrap().clear();
        crate::logging::log(&format!("lobby {:?} (#{}): stopped", self.name(), self.id));
        self.broadcast(
            &Frame::json(ty::CLOSE, &serde_json::json!({"message": "lobby stopped by admin"})),
            None,
        );
        self.broadcast_state();
        self.emit();
    }

    /// Shared epoch reset: the server epoch and lane roster are stopped and
    /// cleared, player tick/ready state is reset, the lobby returns to
    /// `waiting`, and a `LOBBY_STATE` push notifies connected players.
    /// `new_bundle` optionally replaces the servable mission zip and its
    /// header type (the API layer rebuilds it for `custom:` missions edited
    /// since lobby creation); `None` keeps the existing bytes. Callers own
    /// the log line.
    fn reset_to_waiting(&self, new_bundle: Option<(Vec<u8>, i32)>) {
        if let Some(epoch) = self.epoch_handle.lock().unwrap().take() {
            epoch.stop();
        }
        self.player_positions.lock().unwrap().clear();
        self.entities.lock().unwrap().clear();
        self.kill_feed.lock().unwrap().clear();
        self.lane_roster.lock().unwrap().clear();
        self.outbound_drops.store(0, Ordering::Relaxed);
        // `epoch_stats` intentionally survives the reset: it is the last
        // epoch's health telemetry, and admins inspect it precisely when
        // the epoch has ended.
        let new_bundle = new_bundle.map(|(bytes, mission_type)| {
            let sha = crate::security::sha256_hex(&bytes);
            (bytes, sha, mission_type)
        });
        {
            let mut players = self.players.lock().unwrap();
            let hash_changed = new_bundle
                .as_ref()
                .is_some_and(|(_, candidate_sha, _)| *self.mission_sha256.lock().unwrap() != *candidate_sha);
            for player in players.iter_mut().flatten() {
                player.ready = false;
                if hash_changed {
                    player.mission_sha256.clear();
                    player.mission_sync_error = None;
                }
            }
        }
        if let Some((bytes, sha, mission_type)) = new_bundle {
            *self.mission_sha256.lock().unwrap() = sha;
            *self.mission_bytes.lock().unwrap() = bytes;
            self.mission_type.store(mission_type, Ordering::Relaxed);
            *self.mode.lock().unwrap() = lobby_mode_for_mission_type(mission_type).to_string();
        }
        *self.running.lock().unwrap() = false;
        // LOBBY_STATE pushes `state: "waiting"` with cleared ready flags;
        // no CLOSE — connected peers stay joined for the re-ready cycle.
        self.broadcast_state();
        self.emit();
    }

    /// Mission restart: stops the server epoch and returns the lobby to
    /// `waiting`; connected players re-ready into a fresh tick-0 `START`.
    /// `new_bundle` optionally replaces the servable mission zip and its
    /// header type (the API layer rebuilds it for `custom:` missions edited
    /// since lobby creation); `None` keeps the existing bytes and hash.
    pub fn restart(&self, new_bundle: Option<(Vec<u8>, i32)>) -> Result<(), String> {
        self.reset_to_waiting(new_bundle);
        crate::logging::log(&format!(
            "lobby {:?} (#{}) restarted — back to waiting ({} player(s))",
            self.name(),
            self.id,
            self.player_count()
        ));
        Ok(())
    }

    /// Whether the ready-player threshold for starting is met: every
    /// joined player must be ready AND the roster must reach
    /// `min_players` — a bare headcount never launches a lobby.
    pub fn start_threshold_met(&self) -> bool {
        let roster = self.roster();
        let count = roster.len();
        count >= self.min_players.max(1) as usize && roster.iter().all(|entry| entry.ready)
    }

    /// Validate and account for one player chat message. Chat is broadcast
    /// to every client and written to server logs, so it needs both semantic
    /// text validation and a small per-player rate window.
    fn accept_chat(&self, slot: u8, payload: &[u8]) -> Result<String, String> {
        let text = std::str::from_utf8(payload).map_err(|_| "chat must be UTF-8".to_string())?.trim();
        if text.is_empty() {
            return Err("empty chat message".into());
        }
        if text.chars().count() > MAX_CHAT_CHARS {
            return Err(format!("chat message exceeds {MAX_CHAT_CHARS} characters"));
        }
        if text.chars().any(|ch| ch.is_control()) {
            return Err("chat message contains control characters".into());
        }
        let now = std::time::Instant::now();
        let mut players = self.players.lock().unwrap();
        let Some(Some(player)) = players.get_mut(slot as usize) else {
            return Err("player slot is not seated".into());
        };
        while player
            .chat_times
            .front()
            .is_some_and(|at| now.duration_since(*at) >= CHAT_RATE_WINDOW)
        {
            player.chat_times.pop_front();
        }
        if player.chat_times.len() >= MAX_CHAT_PER_WINDOW {
            return Err("chat rate limit exceeded".into());
        }
        player.chat_times.push_back(now);
        Ok(text.to_string())
    }

    /// Account for one mission-bundle transfer request. The bundle is small,
    /// but repeated requests otherwise turn one authenticated game client
    /// into a queue-filling traffic amplifier.
    fn note_mission_download(&self, slot: u8) -> bool {
        let now = std::time::Instant::now();
        let mut players = self.players.lock().unwrap();
        let Some(Some(player)) = players.get_mut(slot as usize) else { return false };
        while player
            .mission_download_times
            .front()
            .is_some_and(|at| now.duration_since(*at) >= MISSION_DOWNLOAD_WINDOW)
        {
            player.mission_download_times.pop_front();
        }
        if player.mission_download_times.len() >= MAX_MISSION_DOWNLOADS_PER_WINDOW {
            return false;
        }
        player.mission_download_times.push_back(now);
        true
    }

    /// Stream the current servable mission bundle to one connected
    /// player. Chunks are queued contiguously on that player's ordered
    /// TCP channel; the terminal hash is computed from the same byte
    /// snapshot, never re-read after a concurrent admin mission swap.
    pub fn send_mission_bundle(&self, slot: u8) {
        if !self.note_mission_download(slot) {
            crate::logging::log(&format!(
                "lobby {:?} (#{}): slot {slot} mission download rate-limited",
                self.name(), self.id
            ));
            return;
        }
        let bytes = self.mission_bytes.lock().unwrap().clone();
        let sha = crate::security::sha256_hex(&bytes);
        for (chunk_index, chunk) in bytes.chunks(CHUNK).enumerate() {
            let mut payload = Vec::with_capacity(4 + chunk.len());
            payload.extend_from_slice(&((chunk_index * CHUNK) as u32).to_le_bytes());
            payload.extend_from_slice(chunk);
            self.send_to(slot, &Frame { ty: ty::MISSION_CHUNK, payload });
        }
        let mut done_payload = Vec::with_capacity(36);
        done_payload.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        done_payload.extend_from_slice(crate::hex::hex_decode(&sha).unwrap_or_default().as_slice());
        self.send_to(slot, &Frame { ty: ty::MISSION_DONE, payload: done_payload });
    }

    /// Rename one seated player while the lobby is waiting. Display names
    /// are presentation metadata rather than simulation input, so this edit
    /// deliberately preserves ready flags and loadout selections.
    pub fn rename_player(&self, slot: u8, name: &str) -> Result<(), String> {
        validate_player_name(name)?;
        let normalized = name.trim();
        let previous = {
            let running = self.running.lock().unwrap();
            if *running {
                return Err("player name is fixed once the mission starts".into());
            }
            let mut players = self.players.lock().unwrap();
            let Some(Some(seated)) = players.get_mut(slot as usize) else {
                return Err("player slot is not seated".into());
            };
            if seated.name == normalized {
                return Ok(());
            }
            std::mem::replace(&mut seated.name, normalized.to_string())
        };
        crate::logging::log(&format!(
            "lobby {:?} (#{}): slot {slot} renamed from {:?} to {:?}",
            self.name(),
            self.id,
            previous,
            normalized
        ));
        self.broadcast_state();
        self.emit();
        Ok(())
    }

    /// Record one player's preflight loadout selection while waiting.
    /// A selection is locked into the next START roster, so the selecting
    /// player's own ready flag clears - they are mid-configuration and must
    /// reconfirm. Other players' ready flags are untouched: one pilot's
    /// ordnance choice does not change what anyone else agreed to launch
    /// with, and cross-player clearing deadlocks lobbies whose members
    /// finish their loadouts at different times.
    pub fn set_loadout(
        &self,
        slot: u8,
        loadout: proto::LoadoutSelection,
    ) -> Result<(), String> {
        if self.is_running() {
            return Err("loadout is fixed once the mission starts".into());
        }
        if !self.all_players_support_loadout_selection() {
            return Err(format!(
                "a joined player lacks the {} capability",
                proto::CAPABILITY_LOADOUT_SELECTION
            ));
        }
        {
            let mut players = self.players.lock().unwrap();
            let Some(Some(seated)) = players.get_mut(slot as usize) else {
                return Err("player slot is not seated".into());
            };
            if !seated
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_LOADOUT_SELECTION)
            {
                return Err(format!(
                    "player lacks the {} capability",
                    proto::CAPABILITY_LOADOUT_SELECTION
                ));
            }
            seated.loadout = Some(loadout);
            seated.ready = false;
        }
        crate::logging::log(&format!(
            "lobby {:?} (#{}): slot {slot} selected loadout r{} s{} h{} efams={}",
            self.name(),
            self.id,
            loadout.rockets,
            loadout.stingers,
            loadout.hellfires,
            loadout.show_efams
        ));
        self.broadcast_state();
        self.emit();
        Ok(())
    }

    /// Record one player's aircraft selection while waiting. Mirrors
    /// `set_loadout`: the lobby must permit aircraft selection, every
    /// seated player must understand the roster extension, the id must
    /// resolve against the embedded shared roster, and only the selecting
    /// player's ready flag clears - their airframe is locked into the next
    /// START roster, but their choice changes nothing anyone else agreed to.
    pub fn set_aircraft(&self, slot: u8, aircraft: &str) -> Result<(), String> {
        if self.is_running() {
            return Err("aircraft is fixed once the mission starts".into());
        }
        if !self.allow_aircraft_selection() {
            return Err("this lobby does not allow aircraft selection".into());
        }
        if !self.all_players_support_aircraft_selection() {
            return Err(format!(
                "a joined player lacks the {} capability",
                proto::CAPABILITY_AIRCRAFT_SELECTION
            ));
        }
        let normalized = aircraft.trim().to_ascii_lowercase();
        if normalized.is_empty() || normalized.len() > 64 {
            return Err("invalid aircraft id".into());
        }
        if cg_aircraft::resolve_profile(&normalized).is_none()
            && cg_vehicles::resolve(&normalized).is_none()
        {
            return Err(format!("unknown vehicle id {normalized:?}"));
        }
        {
            let mut players = self.players.lock().unwrap();
            let Some(Some(seated)) = players.get_mut(slot as usize) else {
                return Err("player slot is not seated".into());
            };
            if !seated
                .capabilities
                .iter()
                .any(|cap| cap == proto::CAPABILITY_AIRCRAFT_SELECTION)
            {
                return Err(format!(
                    "player lacks the {} capability",
                    proto::CAPABILITY_AIRCRAFT_SELECTION
                ));
            }
            if normalized == cg_aircraft::COMANCHE_ID {
                seated.aircraft = None;
            } else {
                seated.aircraft = Some(normalized.clone());
            }
            seated.ready = false;
        }
        crate::logging::log(&format!(
            "lobby {:?} (#{}): slot {slot} selected aircraft {normalized:?}",
            self.name(),
            self.id
        ));
        self.broadcast_state();
        self.emit();
        Ok(())
    }

    /// Record a client's mission-bundle verification acknowledgement or
    /// failure. Only an exact match against the lobby's current hash is a
    /// success; stale acknowledgements remain visibly unsynced instead of
    /// grandfathering old assets into the next START.
    pub fn note_mission_ack(&self, slot: u8, mission_sha256: &str, error: Option<String>) {
        let outcome = {
            let mut players = self.players.lock().unwrap();
            let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
            let Some(Some(player)) = players.get_mut(slot as usize) else { return };
            if let Some(message) = error.filter(|message| !message.trim().is_empty()) {
                let clipped: String = message.chars().take(240).collect();
                player.mission_sync_error = Some(clipped.clone());
                player.mission_sha256.clear();
                Err(clipped)
            } else if mission_sha256.eq_ignore_ascii_case(&current_mission_sha) {
                player.mission_sha256 = current_mission_sha;
                player.mission_sync_error = None;
                Ok(())
            } else {
                // A successful acknowledgement for any other hash is stale
                // synchronization traffic (for example an A→B→A admin swap
                // while the B transfer was still draining), not proof that
                // the current download failed. It grants no launch
                // permission, but must neither revoke an existing current-hash
                // acknowledgement nor replace client-reported failure state
                // for the current transfer with a false positive.
                if player.mission_sha256 != current_mission_sha {
                    player.mission_sha256.clear();
                }
                Err("stale mission hash".into())
            }
        };
        match outcome {
            Ok(()) => crate::logging::log(&format!(
                "lobby {:?} (#{}): slot {slot} verified the mission bundle",
                self.name(), self.id
            )),
            Err(error) => crate::logging::log(&format!(
                "lobby {:?} (#{}): slot {slot} mission sync failed: {error}",
                self.name(), self.id
            )),
        }
        self.broadcast_state();
        self.emit();
    }

    /// Whether one seated player has verified the exact mission bundle
    /// the lobby currently serves.
    pub fn player_mission_synced(&self, slot: u8) -> bool {
        let players = self.players.lock().unwrap();
        let current_mission_sha = self.mission_sha256.lock().unwrap().clone();
        players
            .get(slot as usize)
            .and_then(|slot_state| slot_state.as_ref())
            .map(|player| {
                !player.mission_sha256.is_empty() && player.mission_sha256 == current_mission_sha
            })
            .unwrap_or(false)
    }

    /// Test hook: shorten the terminal debrief window so reset coverage
    /// does not take the production default.
    pub fn set_terminal_reset_grace(&self, grace: std::time::Duration) {
        *self.terminal_reset_grace.lock().unwrap() = grace;
    }

}

/// Registry of all live lobbies plus the `/ws/lobbies` event feed.
pub struct LobbyManager {
    lobbies: RwLock<HashMap<u32, Arc<Lobby>>>,
    next_id: AtomicU32,
    events: tokio::sync::broadcast::Sender<serde_json::Value>,
    /// Bound UDP game socket shared with every lobby; `None` keeps the
    /// deployment TCP-only (JOIN_ACCEPT then omits `udp_port`).
    udp: Arc<RwLock<Option<Arc<UdpSocket>>>>,
    /// UDP source address → `(lobby_id, slot)` learned from `UDP_BIND`.
    /// Stale entries self-heal: datagrams are dropped when the bound
    /// player is gone or the address no longer matches.
    udp_bindings: Mutex<HashMap<SocketAddr, (u32, u8)>>,
    /// TCP admission control shared by every accepted game connection.
    connection_limiter: Arc<conn::ConnectionLimiter>,
    /// Cheap pre-route admission control for UDP datagrams.
    udp_rate_limiter: conn::UdpRateLimiter,
    /// Directory containing the retail archives (`Cgold.pff` etc.) that
    /// authoritative epochs mount into their private `Vfs`. Shared with
    /// every lobby so `set_asset_dir` updates existing lobbies too;
    /// empty path means authoritative lobbies cannot build a sim and
    /// fail at START.
    asset_dir: Arc<RwLock<std::path::PathBuf>>,
    /// Epoch construction/execution implementation copied onto each lobby.
    epoch_spawner: Arc<EpochSpawner>,
}

impl LobbyManager {
    pub fn new() -> Arc<LobbyManager> {
        Self::new_with_epoch_spawner(Arc::new(game_epoch::spawn))
    }

    /// Construct a manager with an explicit epoch execution seam. This keeps
    /// lobby lifecycle/protocol integration tests independent of copyrighted
    /// retail assets while production continues to use [`game_epoch::spawn`].
    pub fn new_with_epoch_spawner(epoch_spawner: Arc<EpochSpawner>) -> Arc<LobbyManager> {
        let (events, _) = tokio::sync::broadcast::channel(512);
        Arc::new(LobbyManager {
            lobbies: RwLock::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            events,
            udp: Arc::new(RwLock::new(None)),
            udp_bindings: Mutex::new(HashMap::new()),
            connection_limiter: Arc::new(conn::ConnectionLimiter::default()),
            udp_rate_limiter: conn::UdpRateLimiter::default(),
            asset_dir: Arc::new(RwLock::new(std::path::PathBuf::new())),
            epoch_spawner,
        })
    }

    /// Install the retail-asset directory authoritative epochs mount.
    /// Called by `AppState` once the asset vault resolves its directory —
    /// at startup and again after a setup upload — and shared with every
    /// lobby, so lobbies created before the assets arrived still build
    /// epochs against the resolved directory.
    pub fn set_asset_dir(&self, dir: std::path::PathBuf) {
        *self.asset_dir.write().unwrap() = dir;
    }

    /// Install the UDP game socket after startup bind; every lobby
    /// created afterwards (and every `JOIN_ACCEPT` they emit) sees it.
    pub fn set_udp(&self, socket: Arc<UdpSocket>) {
        *self.udp.write().unwrap() = Some(socket);
    }

    /// Route table lookup for an inbound datagram's source address.
    fn udp_route(&self, peer_addr: SocketAddr) -> Option<(u32, u8)> {
        self.udp_bindings.lock().unwrap().get(&peer_addr).copied()
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<serde_json::Value> {
        self.events.subscribe()
    }

    pub fn create(&self, spec: NewLobby) -> Result<Arc<Lobby>, String> {
        validate_lobby_name(&spec.name)?;
        validate_mode_mission_compatibility(&spec.mode, spec.mission_type, &spec.mission_ref)?;
        let name = spec.name.trim().to_string();
        if !(1..=10).contains(&spec.min_players) || !(1..=10).contains(&spec.max_players) {
            return Err("player bounds must be within 1..=10".into());
        }
        if spec.min_players > spec.max_players {
            return Err("min_players exceeds max_players".into());
        }
        proto::validate_death_policy(&spec.modifiers.death_policy)?;
        let death_policy_index = proto::DEATH_POLICIES
            .iter()
            .position(|candidate| *candidate == spec.modifiers.death_policy)
            .expect("validated death policy") as u8;
        let requested_sync_mode = spec.sync_mode.trim();
        let sync_mode = match requested_sync_mode {
            "" | "modern" => "modern".to_string(),
            "lockstep" | "authoritative" => {
                return Err(format!(
                    "sync_mode {requested_sync_mode:?} is not supported; thin-client multiplayer is required"
                ))
            }
            _ => return Err("sync_mode must be \"modern\"".into()),
        };
        if let Some(tuning) = &spec.gameplay_tuning {
            if !tuning.is_valid() {
                return Err("invalid gameplay tuning profile".into());
            }
        }
        let gameplay_tuning = spec
            .gameplay_tuning
            .and_then(|tuning| (!tuning.is_stock()).then_some(tuning));
        if self
            .lobbies
            .read()
            .unwrap()
            .values()
            .any(|lobby| lobby.name() == name)
        {
            return Err(format!("lobby name {:?} already in use", name));
        }
        let lobby_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (salt, hash) = spec
            .join_password
            .filter(|password| !password.is_empty())
            .map(|password| {
                let salt = crate::security::rand_hex(16);
                (Some(salt.clone()), Some(crate::security::sha256_hex(format!("{salt}{password}").as_bytes())))
            })
            .unwrap_or((None, None));
        let asset_dir = self.asset_dir.clone();
        let lobby = Arc::new_cyclic(|me| Lobby {
            id: lobby_id,
            name: Mutex::new(name),
            mode: Mutex::new(spec.mode),
            mission_type: AtomicI32::new(spec.mission_type),
            min_players: spec.min_players,
            max_players: spec.max_players,
            pass_salt: salt,
            pass_hash: hash,
            mission_ref: Mutex::new(spec.mission_ref),
            mission_sha256: Mutex::new(crate::security::sha256_hex(&spec.mission_bytes)),
            mission_bytes: Mutex::new(spec.mission_bytes),
            modifiers: spec.modifiers,
            death_policy: AtomicU8::new(death_policy_index),
            enhanced_rockets: AtomicBool::new(spec.enhanced_rockets),
            enhanced_cannon: AtomicBool::new(spec.enhanced_cannon),
            enhanced_hellfires: AtomicBool::new(spec.enhanced_hellfires),
            allow_enhanced_render_distance: AtomicBool::new(spec.allow_enhanced_render_distance),
            allow_aircraft_selection: AtomicBool::new(spec.allow_aircraft_selection),
            gameplay_tuning: Mutex::new(gameplay_tuning),
            running: Mutex::new(false),
            join_password_throttle: LoginThrottle::default(),
            kicked_until: Mutex::new(HashMap::new()),
            terminal_reset_grace: Mutex::new(TERMINAL_RESET_GRACE),
            epoch: AtomicU32::new(0),
            players: Mutex::new((0..10).map(|_| None).collect()),
            lane_roster: Mutex::new(Vec::new()),
            udp_addrs: Mutex::new(HashMap::new()),
            udp_socket: self.udp.clone(),
            events: self.events.clone(),
            outbound_drops: AtomicU64::new(0),
            epoch_stats: Mutex::new(None),
            player_positions: Mutex::new(Vec::new()),
            entities: Mutex::new(HashMap::new()),
            kill_feed: Mutex::new(std::collections::VecDeque::new()),
            epoch_transport: Mutex::new(HashMap::new()),
            sync_mode,
            epoch_handle: Mutex::new(None),
            lifecycle_seq: AtomicU64::new(0),
            asset_dir,
            epoch_spawner: self.epoch_spawner.clone(),
            me: me.clone(),
        });
        self.lobbies.write().unwrap().insert(lobby_id, lobby.clone());
        crate::logging::log(&format!(
            "lobby {:?} (#{}) created: mode={} players={}-{} mission={}",
            lobby.name(), lobby_id, lobby.mode(), lobby.min_players, lobby.max_players, lobby.mission_ref()
        ));
        let _ = self.events.send(serde_json::json!({"type": "lobby_list", "lobbies": self.list_json()}));
        Ok(lobby)
    }

    pub fn get(&self, lobby_id: u32) -> Option<Arc<Lobby>> {
        self.lobbies.read().unwrap().get(&lobby_id).cloned()
    }

    /// Apply an atomic administrative lobby update. Name uniqueness is a
    /// manager-wide invariant, so validation and mutation happen under the
    /// lobby-map write lock; `Lobby::apply_update` still validates every
    /// requested field before mutating any one of them.
    pub fn update(&self, lobby_id: u32, update: AdminLobbyUpdate) -> Result<Arc<Lobby>, String> {
        let lobbies = self.lobbies.write().unwrap();
        let Some(lobby) = lobbies.get(&lobby_id).cloned() else {
            return Err("no such lobby".into());
        };
        if let Some(name) = update.name.as_deref() {
            validate_lobby_name(name)?;
            let normalized = name.trim();
            if lobbies
                .values()
                .any(|other| other.id != lobby_id && other.name() == normalized)
            {
                return Err(format!("lobby name {normalized:?} already in use"));
            }
        }
        lobby.apply_admin_update(update)?;
        Ok(lobby)
    }

    pub fn remove(&self, lobby_id: u32) -> bool {
        let gone = self.lobbies.write().unwrap().remove(&lobby_id);
        if let Some(lobby) = gone {
            crate::logging::log(&format!("lobby {:?} (#{lobby_id}) closed", lobby.name()));
            let _ = self.events.send(serde_json::json!({"type": "lobby_list", "lobbies": self.list_json()}));
            true
        } else {
            false
        }
    }

    pub fn list_json(&self) -> Vec<serde_json::Value> {
        self.lobbies.read().unwrap().values().map(|lobby| lobby.snapshot_json()).collect()
    }

    /// Compact unauthenticated browse summaries. Administrative telemetry —
    /// live positions, entities, simulation health, and transport counters —
    /// stays on authenticated/joined surfaces rather than amplifying tiny
    /// pre-join LOBBY_LIST_REQ frames into large responses.
    pub fn list_summary_json(&self) -> Vec<serde_json::Value> {
        self.lobbies
            .read()
            .unwrap()
            .values()
            .map(|lobby| {
                let mut snapshot = lobby.snapshot_json();
                if let Some(object) = snapshot.as_object_mut() {
                    for key in ["positions", "entities", "modern_stats", "outbound_drops"] {
                        object.remove(key);
                    }
                }
                snapshot
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_lobby(manager: &LobbyManager) -> Arc<Lobby> {
        manager
            .create(NewLobby {
                name: "positions".into(),
                mode: "coop".into(),
                min_players: 1,
                max_players: 4,
                join_password: None,
                mission_ref: "retail:C1M1".into(),
                mission_bytes: Vec::new(),
                mission_type: 0,
                modifiers: Modifiers::default(),
                enhanced_rockets: false,
                enhanced_cannon: false,
                enhanced_hellfires: false,
                allow_enhanced_render_distance: false,
                allow_aircraft_selection: false,
                gameplay_tuning: None,
                sync_mode: "modern".into(),
            })
            .unwrap()
    }

    #[test]
    fn lane_vehicle_resolution_uses_gameplay_roster_profiles() {
        for profile in [
            lane_vehicle_profile(false, Some("hind")),
            lane_vehicle_profile(true, None),
            lane_vehicle_profile(true, Some("not-an-aircraft")),
        ] {
            assert_eq!(profile, cg_aircraft::comanche_profile());
            assert_eq!(profile.cannon_fire_control_refresh_period, 1);
        }

        let hind = lane_vehicle_profile(true, Some("hind"));
        assert_eq!(hind, cg_aircraft::resolve_profile("hind").unwrap());
        assert_eq!(hind.cannon_fire_control_refresh_period, 1);
    }

    #[test]
    fn player_positions_feed_snapshots_and_clear_on_reset() {
        let manager = LobbyManager::new();
        let mut events = manager.subscribe();
        let lobby = test_lobby(&manager);
        assert_eq!(events.try_recv().unwrap()["type"], "lobby_list");

        lobby.note_player_positions(
            42,
            vec![PlayerPositionTelemetry {
                slot: 2,
                x: -1,
                z: 0x0020_0000,
                alt: 0x1000,
                yaw: 0x8000_0000,
                vx: 0,
                vz: 0,
                class: 0,
                alive: true,
            }],
        );

        let event = events.try_recv().unwrap();
        assert_eq!(event["type"], "player_positions");
        assert_eq!(event["lobby_id"], lobby.id);
        assert_eq!(event["tick"], 42);
        assert_eq!(event["positions"][0]["slot"], 2);
        assert_eq!(event["positions"][0]["x"], -1);

        let snapshot = lobby.snapshot_json();
        assert_eq!(snapshot["positions"][0]["slot"], 2);
        assert_eq!(snapshot["positions"][0]["z"], 0x0020_0000);
        assert_eq!(snapshot["positions"][0]["yaw"], 0x8000_0000u32);

        lobby.reset_to_waiting(None);
        assert_eq!(lobby.snapshot_json()["positions"].as_array().unwrap().len(), 0);
    }

    fn entity(id: u32, x: i32, alive: bool) -> EntityTelemetry {
        EntityTelemetry {
            id,
            x,
            z: 0x0020_0000,
            alt: 0x1000,
            yaw: 0x8000_0000,
            vx: 0,
            vz: 0,
            class: 0,
            kind: "vehicle",
            team: "red",
            wingman: false,
            alive,
        }
    }

    #[test]
    fn entity_positions_merge_deltas_replace_on_full_and_clear_on_reset() {
        let manager = LobbyManager::new();
        let mut events = manager.subscribe();
        let lobby = test_lobby(&manager);
        assert_eq!(events.try_recv().unwrap()["type"], "lobby_list");

        // Delta upserts accumulate by object id.
        lobby.note_entity_positions(6, false, vec![entity(10, 100, true), entity(11, 200, true)]);
        lobby.note_entity_positions(12, false, vec![entity(10, 150, true)]);
        let snapshot = lobby.snapshot_json();
        let entities = snapshot["entities"].as_array().unwrap();
        assert_eq!(entities.len(), 2);
        assert_eq!(entities[0]["id"], 10);
        assert_eq!(entities[0]["x"], 150);
        assert_eq!(entities[1]["id"], 11);

        let event = events.try_recv().unwrap();
        assert_eq!(event["type"], "entity_positions");
        assert_eq!(event["full"], false);
        assert_eq!(event["entities"][0]["team"], "red");

        // Removal markers drop entries from the cache.
        lobby.note_entity_positions(18, false, vec![entity(10, 0, false)]);
        let entities = lobby.snapshot_json()["entities"].as_array().unwrap().clone();
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0]["id"], 11);

        // Full emissions replace rather than merge.
        lobby.note_entity_positions(600, true, vec![entity(20, 300, true)]);
        let entities = lobby.snapshot_json()["entities"].as_array().unwrap().clone();
        assert_eq!(entities.len(), 1);
        assert_eq!(entities[0]["id"], 20);

        lobby.reset_to_waiting(None);
        assert_eq!(lobby.snapshot_json()["entities"].as_array().unwrap().len(), 0);
    }
}

