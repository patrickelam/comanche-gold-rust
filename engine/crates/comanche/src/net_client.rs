//! Server-authoritative network client for `cg-server`.
//!
//! Speaks the framed TCP/UDP protocol from `server/crates/cg-server/src/proto.rs`:
//! `[u16 LE payload_len][u8 type][payload]`. Handshake and lifecycle payloads
//! are JSON; input, acknowledgement, baseline, and world-update frames
//! use the compact versioned `cg-netproto` encodings. The client is a thin
//! presentation/prediction endpoint: the server owns simulation advancement.

use crate::prediction::{OwnshipPredictor, ReconciliationReport};
use crate::replica::Replica;
use std::collections::{BTreeMap, VecDeque};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::time::Instant;

mod lobby;
mod epoch;
mod transport;

pub use lobby::{bundle_mission_stem, extract_stored_zip, list_lobbies, LobbySummary};
pub(crate) use lobby::{parse_gameplay_tuning, parse_roster};
use lobby::MissionDownload;

#[allow(unused_imports)]
pub(crate) use epoch::{
    BaselineDecodeReport, DecodeReport, QueueMetrics, ServiceReport,
};
use epoch::{QueuedBaselinePayload, QueuedDelta, QueuedFrame, UdpInputFallback};

#[allow(unused_imports)]
pub use transport::{ty, Frame, PROTO_VERSION};
pub(crate) use transport::{NetImpairmentConfig, NetworkPollReport, TransportDiagnostics};
use transport::NetImpairment;

#[derive(Debug, Clone)]
pub struct RosterEntry {
    pub slot: u8,
    pub name: String,
    pub ready: bool,
    /// Server truth for whether this player verified the exact mission
    /// bundle the lobby will launch. Absent on pre-sync servers.
    pub mission_synced: bool,
    #[allow(dead_code)]
    pub mission_sync_error: Option<String>,
    /// Server-mirrored per-player preflight stores; absent uses the
    /// mission-header default loadout.
    pub loadout: Option<cg_mission::LoadoutStores>,
    /// Server-mirrored per-player aircraft selection (embedded shared
    /// roster id); absent flies the oracle Comanche.
    pub aircraft: Option<String>,
}

#[derive(Debug, Clone)]
pub struct JoinAccept {
    pub slot: u8,
    pub lobby_id: u32,
    pub lobby_name: String,
    #[allow(dead_code)]
    pub mode: String,
    /// Ready-player threshold for START - mirrors the server's
    /// `start_threshold_met` so the lobby screen can show why START is
    /// still blocked before the request goes out.
    pub min_players: u8,
    pub mission_ref: String,
    pub mission_sha256: String,
    pub roster: Vec<RosterEntry>,
    /// Respawn/death ruleset advertised for the next START; live
    /// waiting-lobby edits arrive in LOBBY_STATE and the authoritative
    /// copy is locked into START modifiers.
    pub death_policy: String,
    /// Lobby visual permission: the local `enhanced_render_distance`
    /// preset may be enabled only when this is true. Defaults false on
    /// pre-enhancement servers - default-deny.
    #[allow(dead_code)]
    pub allow_enhanced_render_distance: bool,
    /// Lobby gameplay permission: players may select non-Comanche
    /// aircraft. Defaults false on pre-selection servers - default-deny.
    pub allow_aircraft_selection: bool,
    /// UDP data-channel port advertised by the server; `None` keeps the
    /// whole protocol on TCP (older servers).
    pub udp_port: Option<u16>,
    /// Per-join secret echoed in the first UDP `UDP_BIND` datagram.
    pub udp_token: Option<u64>,
}

/// Deterministic lobby modifiers locked into `START` (mirror of the
/// server's `Modifiers` wire shape). Unknown future `custom_flags` and
/// `death_policy` values are kept verbatim so older clients deserialize
/// newer lobbies; `death_policy` falls back to `manual_respawn`.
#[derive(Debug, Clone)]
pub struct LobbyModifiers {
    pub ammo_multiplier: f64,
    pub player_damage_scale: f64,
    pub enemy_damage_scale: f64,
    pub infinite_ammo: bool,
    pub invulnerable_players: bool,
    pub weather_override: Option<i32>,
    pub death_policy: String,
    pub custom_flags: BTreeMap<String, serde_json::Value>,
    /// Server-authoritative gameplay tuning profile locked into START
    /// (`modifiers.tuning`). `None` is the server-defined stock profile -
    /// in a lobby the local `[tuning]` config is never consulted.
    pub gameplay_tuning: Option<cg_core::sim::GameplayTuning>,
}

impl Default for LobbyModifiers {
    fn default() -> Self {
        LobbyModifiers {
            ammo_multiplier: 1.0,
            player_damage_scale: 1.0,
            enemy_damage_scale: 1.0,
            infinite_ammo: false,
            invulnerable_players: false,
            weather_override: None,
            death_policy: "manual_respawn".to_string(),
            custom_flags: BTreeMap::new(),
            gameplay_tuning: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct StartInfo {
    /// Server-stamped multiplayer epoch counter (`START.epoch`); zero on
    /// pre-epoch servers.
    #[allow(dead_code)]
    pub epoch: u32,
    /// Servable bundle hash stamped into `START` so the client can verify
    /// its loaded mission before tick 0.
    #[allow(dead_code)]
    pub mission_sha256: String,
    pub modifiers: LobbyModifiers,
    pub roster: Vec<RosterEntry>,
    /// Lobby visual permission locked at START: the local
    /// `terrain_distance`/`object_distance` presets may be enabled only
    /// when true.
    /// Defaults false on pre-enhancement servers - default-deny.
    pub allow_enhanced_render_distance: bool,
    /// Lobby gameplay permission locked at START: non-Comanche roster
    /// aircraft apply only when true. Defaults false on pre-selection
    /// servers - default-deny.
    pub allow_aircraft_selection: bool,
}

/// Lobby and lifecycle traffic surfaced to the caller between presented quanta.
#[derive(Debug)]
pub enum NetEvent {
    LobbyState(serde_json::Value),
    Chat {
        slot: u8,
        text: String,
    },
    /// `slot` left the lobby.
    PeerLeft {
        slot: u8,
    },
    Kicked(u8),
    /// `MISSION_RESULT{tick,state}` - the server-decided mission outcome.
    MissionResult {
        tick: u32,
        state: i32,
    },
    Close(String),
}

/// Multiplayer client. Owns the sockets and protocol-side
/// mission-sync/world-update reassembly state; the caller drives input
/// publication and bounded world-state service through `NetSession`.
pub struct NetClient {
    stream: TcpStream,
    /// Nonblocking UDP socket + server target for hot-path traffic.
    /// `None` when the server advertises no UDP port or the local bind failed.
    udp: Option<(UdpSocket, SocketAddr)>,
    pub accept: JoinAccept,
    /// Latest successfully verified mission bundle (STORED zip). A failed
    /// or stale download never overwrites this value, so asset installation
    /// can never silently consume bytes whose hash was not acknowledged.
    pub mission_bundle: Option<Vec<u8>>,
    /// Hash of `mission_bundle`, or empty before the first verified
    /// transfer. START is rejected locally when it names any other hash.
    verified_mission_sha256: String,
    /// In-flight re-sync state while the lobby is waiting.
    mission_download: Option<MissionDownload>,
    /// Latest local transfer/verification failure. Surfaced in the waiting
    /// lobby and reported to the server in MISSION_ACK.
    mission_sync_error: Option<String>,
    /// Hash for which this connection has already transmitted a successful
    /// MISSION_ACK. A lobby hash change invalidates the server-side ack;
    /// when the hash later returns to bytes the client still holds, this
    /// field drives exactly one re-acknowledgement instead of a feedback
    /// loop of LOBBY_STATE/ACK messages.
    server_mission_ack_sha256: String,
    /// Monotonic count of successful verified bundle installs in this
    /// client object; the menu uses it to remount changed mission assets.
    mission_sync_version: u64,
    /// Baseline TCP chunk reassembly. Canonical completed payloads
    /// are decoded once and queued for the mission runtime.
    baseline_reassembler: cg_netproto::BaselineReassembler,
    /// Canonical complete baseline payloads whose fixed-width object decode is
    /// staged across display frames. TCP ordering makes a later complete
    /// baseline a full replacement of earlier recovery state.
    baseline_payloads: VecDeque<QueuedBaselinePayload>,
    /// Active budgeted baseline decode. The partial value is private to this
    /// decoder and is never visible to the replica; only a complete canonical
    /// baseline enters `baselines` for atomic application.
    baseline_decoder: Option<cg_netproto::IncrementalBaselineDecoder>,
    /// Complete baselines awaiting application by the mission runtime.
    baselines: VecDeque<cg_netproto::WorldBaseline>,
    /// Raw world frames received but not yet decoded. Keeping ingress
    /// separate from decode is what prevents a split world burst from turning
    /// the nonblocking socket drain into unbounded display-thread work.
    udp_raw: VecDeque<QueuedFrame>,
    /// Bounded decoded world datagrams awaiting application. Entries
    /// are complete states, so overflow may retire older transform-only state;
    /// event-carrying datagrams are retained ahead of them because stable-id
    /// one-shot effects are not reconstructible from later transforms.
    deltas: VecDeque<QueuedDelta>,
    /// Newest input acknowledgement; older frontiers are obsolete
    /// for edge-retransmission pruning. Ownship rebasing does not use this
    /// datagram at all: applied-input frontiers travel inside the lane
    /// snapshot itself so rebase ingredients are always tick-coherent.
    input_ack: Option<cg_netproto::InputAck>,
    /// UDP-uplink health for input. A learned blackhole persists
    /// across mission epochs on this connection; sequence/frontier state is
    /// reset with each epoch.
    udp_input_fallback: UdpInputFallback,
    /// Debug impairment profile (explicitly configured; disabled by default).
    impairment: NetImpairment,
    /// Outbound UDP datagrams held by impairment latency.
    udp_tx_delay: VecDeque<(Instant, Vec<u8>)>,
    /// Inbound UDP frames held by impairment latency: release time and frame.
    /// Queue-age diagnostics start at release into the client-visible
    /// ingress stream; the impairment hold itself emulates network transit,
    /// not display-thread backlog.
    udp_rx_delay: VecDeque<(Instant, Frame)>,
    /// Queue-depth/drop telemetry for bounded transport buffers.
    pub(crate) transport_diagnostics: TransportDiagnostics,
    /// UDP_BIND refresh state: (frame bytes, target, last sent). Resent
    /// on `UDP_BIND_RETRY` cadence for the session's life - the first
    /// copy can be lost on a real internet path, and later copies heal
    /// NAT rebinding. `bind_udp` is idempotent server-side.
    udp_bind_refresh: Option<(Vec<u8>, SocketAddr, Instant)>,
    backlog: VecDeque<Frame>,
    pub events: Vec<NetEvent>,
    eof: bool,
}

/// Per-session multiplayer endpoint. Lobby slots are sorted to form
/// the lane order used by mission construction and server world state.
pub struct NetSession {
    pub client: NetClient,
    /// Sorted active lobby slots; index is the sim lane.
    pub slot_lanes: Vec<u8>,
    /// This client's sim lane index.
    pub local_lane: usize,
    pub peer_left: Vec<u8>,
    pub close_reason: Option<String>,
    /// Lobby roster sorted by wire slot - index aligns with `slot_lanes`
    /// (the sim lane order). Retained for host-side presentation such as
    /// the debrief ranking rows; names never feed the sim.
    pub roster: Vec<RosterEntry>,
    /// Lobby modifiers locked into this epoch's `START`. The server applies
    /// them to simulation; the client uses the death policy for local
    /// respawn-command presentation and retains the set for host reporting.
    pub modifiers: LobbyModifiers,
    /// `START`-locked visual permission (`allow_enhanced_render_distance`).
    /// Host wiring MUST gate the local
    /// `[enhancements] terrain_distance`/`object_distance` config on this
    /// flag for
    /// networked sessions - the local key alone never enables the preset
    /// in a lobby that forbids it. Presentation only; never enters network
    /// input or authoritative simulation state.
    pub allow_enhanced_render_distance: bool,
    /// `KICKED` arrived for the local slot - the host surfaces a kick
    /// notice rather than a generic disconnect.
    pub kicked: bool,
    /// A `LOBBY_STATE{state:"waiting"}` transition observed while the
    /// session was in-mission: the lobby was reset underneath the mission
    /// (admin restart/stop/empty). The host unwinds to the lobby screen
    /// with the connection intact. `MISSION_RESULT`-driven ends surface
    /// through `mission_result` instead and take precedence.
    pub lobby_reset: bool,
    /// Server-decided mission outcome `(tick, mission_state)`. An in-mission
    /// client enters the debrief from authoritative world state.
    pub mission_result: Option<(u32, i32)>,
    /// EXIT has already been sent - `disconnect` is idempotent so the BAR0
    /// DISC path and the host unwind cannot double-send the frame.
    sent_exit: bool,
    /// Wire epoch copied from START. Input frames are rejected
    /// server-side if this does not match the running epoch.
    pub epoch: u32,
    /// Authoritative interpolated world replica fed by complete-state
    /// baselines/deltas. It owns loss recovery, event deduplication, and
    /// remote-entity sample history.
    pub replica: Replica,
    /// Local ownship predictor. It integrates the canonical packed control
    /// bytes immediately on input production and rebases onto authoritative
    /// ownship state as server acknowledgements arrive.
    pub predictor: OwnshipPredictor,
    /// Next monotonically increasing continuous-input sequence.
    /// Sequence zero is reserved as the protocol's empty acknowledgement
    /// frontier. Continuous records use newest-wins ordering in this space.
    continuous_input_seq: u32,
    /// Next sequence in the independent dense exactly-once edge space. Edge
    /// sequence numbers are allocated only when an edge exists, so a missing
    /// number unambiguously names a lost edge retransmission rather than an
    /// ordinary input quantum that happened to carry no edge.
    edge_input_seq: u32,
    /// Edge-bearing records awaiting the server's applied-edge frontier.
    /// Retransmission reuses the original sequence and exact bytes so the
    /// server can deduplicate them after either loss or reordering.
    unacked_edges: BTreeMap<u32, [u8; 8]>,
    /// Presented-input quanta until the next unacknowledged-edge redundancy
    /// burst. Six quanta is roughly 100 ms at the shell cadence.
    edge_retransmit_countdown: u32,
    /// Throttle for replica resync requests. TCP is reliable, but a stale
    /// epoch/server race can still leave a request unanswered; reissuing no
    /// more than once per second keeps recovery bounded without request spam.
    last_resync_request: Option<Instant>,
    /// Newest reconciliation report, retained for host telemetry.
    pub last_reconcile: Option<ReconciliationReport>,
    /// Significant-correction trace lines awaiting host drain into the
    /// netplay log. Each line carries the attribution fields needed to
    /// classify the correction source: snapshot tick/identity, lane input
    /// frontiers, pending/replayed counts, pre/post positions and
    /// velocities, and the transport/lifecycle flags active that quantum.
    pub correction_trace: Vec<String>,
    /// Count of accepted-update quanta whose rebase was deferred because no
    /// exact-tick object+lane pair was available. Diagnostic only.
    pub rebase_skips: u64,
    /// Stable-id world events held for clock-aligned release, keyed by their
    /// emission server tick. Events must not voice at packet-arrival time:
    /// independent per-client ingress scheduling then decides when a sound
    /// plays, so the same trigger voice reaches two pilots at audibly
    /// different moments. Release instead happens when the presentation
    /// interpolation clock - the timeline both clients slew toward the same
    /// authoritative target - reaches the event's own tick, which also
    /// aligns audible events with the interpolated visual world state that
    /// produced them.
    pub scheduled_events: BTreeMap<u64, Vec<cg_netproto::WorldEvent>>,
}

impl NetSession {
    pub fn new(client: NetClient, start: &StartInfo) -> NetSession {
        let mut slot_lanes: Vec<u8> = start.roster.iter().map(|member| member.slot).collect();
        if !slot_lanes.contains(&client.accept.slot) {
            slot_lanes.push(client.accept.slot);
        }
        slot_lanes.sort_unstable();
        let mut roster = start.roster.clone();
        roster.sort_by_key(|entry| entry.slot);
        let local_lane = slot_lanes
            .iter()
            .position(|&slot| slot == client.accept.slot)
            .unwrap_or(0);
        NetSession {
            client,
            slot_lanes,
            local_lane,
            peer_left: Vec::new(),
            close_reason: None,
            roster,
            modifiers: start.modifiers.clone(),
            allow_enhanced_render_distance: start.allow_enhanced_render_distance,
            kicked: false,
            lobby_reset: false,
            mission_result: None,
            sent_exit: false,
            epoch: start.epoch,
            replica: Replica::new(start.epoch),
            predictor: OwnshipPredictor::new(),
            continuous_input_seq: 0,
            edge_input_seq: 0,
            unacked_edges: BTreeMap::new(),
            edge_retransmit_countdown: 0,
            last_resync_request: None,
            last_reconcile: None,
            correction_trace: Vec::new(),
            rebase_skips: 0,
            scheduled_events: BTreeMap::new(),
        }
    }

    pub fn player_count(&self) -> usize {
        self.slot_lanes.len()
    }

    /// Harvest pending events into session bookkeeping. Called directly by
    /// the host each quantum so lifecycle outcomes (mission result, lobby
    /// reset, peer departures, kicks, and close reasons) take effect even
    /// when no baseline or world update is ready.
    pub(crate) fn harvest(&mut self) {
        for event in std::mem::take(&mut self.client.events) {
            match event {
                NetEvent::PeerLeft { slot } => {
                    if !self.peer_left.contains(&slot) {
                        self.peer_left.push(slot);
                    }
                }
                NetEvent::Kicked(slot) => {
                    if slot == self.client.accept.slot {
                        self.kicked = true;
                        self.close_reason = Some("kicked from lobby".to_string());
                    }
                }
                NetEvent::Close(message) => self.close_reason = Some(message),
                NetEvent::MissionResult { tick, state } => {
                    self.mission_result = Some((tick, state));
                }
                NetEvent::LobbyState(json) => {
                    if json["state"].as_str() == Some("waiting") {
                        self.lobby_reset = true;
                    }
                }
                _ => {}
            }
        }
    }

    /// Poll UDP/TCP network input without blocking and harvest any lifecycle
    /// frames that arrived. This is the shell-quantum service point that keeps
    /// departure, kick, close, mission-result, and lobby-reset handling live
    /// even when no world update is due.
    pub fn poll_network(&mut self) -> Result<(), String> {
        self.client.poll_network()?;
        self.harvest();
        Ok(())
    }

    pub(crate) fn poll_network_report(&mut self) -> Result<NetworkPollReport, String> {
        let report = self.client.poll_network_report()?;
        self.harvest();
        Ok(report)
    }

    /// Graceful leave - mirrors the oracle's DISC path for non-interactive
    /// drivers. Idempotent: BAR0 DISC, the host unwind, and Drop paths can
    /// all invoke it without putting a second EXIT on the wire.
    pub fn disconnect(&mut self) {
        if self.sent_exit {
            return;
        }
        self.sent_exit = true;
        let _ = self.client.send_exit();
    }

}

/// A `NetClient` bound to the read/write half of a loopback pair plus
/// the server half, so tests can drive `dispatch`/`harvest` and read
/// what the client puts on the wire.
#[cfg(test)]
fn test_client_pair() -> (NetClient, TcpStream) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client_stream = TcpStream::connect(addr).unwrap();
    let (server_stream, _) = listener.accept().unwrap();
    server_stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let client = NetClient {
        stream: client_stream,
        udp: None,
        accept: JoinAccept {
            slot: 0,
            lobby_id: 1,
            lobby_name: "test".into(),
            mode: "coop".into(),
            mission_ref: "custom:test".into(),
            mission_sha256: "aa".into(),
            min_players: 1,
            roster: Vec::new(),
            death_policy: "manual_respawn".into(),
            allow_enhanced_render_distance: false,
            allow_aircraft_selection: false,
            udp_port: None,
            udp_token: None,
        },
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
        impairment: NetImpairment::default(),
        udp_tx_delay: VecDeque::new(),
        udp_rx_delay: VecDeque::new(),
        transport_diagnostics: TransportDiagnostics::default(),
        udp_bind_refresh: None,
        backlog: VecDeque::new(),
        events: Vec::new(),
        eof: false,
    };
    (client, server_stream)
}

#[cfg(test)]
fn test_start_info() -> StartInfo {
    StartInfo {
        epoch: 0,
        mission_sha256: String::new(),
        modifiers: LobbyModifiers::default(),
        roster: Vec::new(),
        allow_enhanced_render_distance: false,
        allow_aircraft_selection: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mission_result_and_waiting_harvest() {
        let (client, _server) = test_client_pair();
        let mut session = NetSession::new(client, &test_start_info());
        // A mid-mission `running` snapshot is informational only.
        session.client.dispatch(
            ty::LOBBY_STATE,
            serde_json::to_vec(&json!({"state": "running"})).unwrap(),
        );
        session.harvest();
        assert!(!session.lobby_reset);
        assert!(session.mission_result.is_none());
        // The server-decided outcome and the reset transition land separately.
        session.client.dispatch(
            ty::MISSION_RESULT,
            serde_json::to_vec(&json!({"tick": 42, "state": 1})).unwrap(),
        );
        session.client.dispatch(
            ty::LOBBY_STATE,
            serde_json::to_vec(&json!({"state": "waiting"})).unwrap(),
        );
        session.harvest();
        assert_eq!(session.mission_result, Some((42, 1)));
        assert!(session.lobby_reset);
    }

    #[test]
    fn kicked_self_latches_reason_other_slots_do_not() {
        let (client, _server) = test_client_pair();
        let mut session = NetSession::new(client, &test_start_info());
        session.client.dispatch(ty::KICKED, vec![3]);
        session.harvest();
        assert!(!session.kicked);
        assert!(session.close_reason.is_none());
        session.client.dispatch(ty::KICKED, vec![0]); // local slot
        session.harvest();
        assert!(session.kicked);
        assert!(session.close_reason.is_some());
    }

    #[test]
    fn session_modifiers_come_from_start() {
        let (client, _server) = test_client_pair();
        let mut start = test_start_info();
        start.modifiers.death_policy = "spectate_until_wipe".to_string();
        start.modifiers.ammo_multiplier = 4.0;
        let session = NetSession::new(client, &start);
        assert_eq!(session.modifiers.death_policy, "spectate_until_wipe");
        assert_eq!(session.modifiers.ammo_multiplier, 4.0);
    }


}

/// End-to-end multiplayer tests: spawn a real `cg-server` plus
/// headless `comanche` clients and verify prediction, replication,
/// recovery, lifecycle, and impairment behavior.
#[cfg(test)]
mod e2e;
