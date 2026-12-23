//! Game-epoch runner: server-authoritative thin-client state stream.
//!
//! One `cg_core::Sim` steps at 60 Hz on a dedicated thread; clients receive
//! TCP baselines plus bounded 10 Hz world deltas and 20 Hz per-lane input
//! acknowledgements.

use crate::epoch_assets::{build_epoch_vfs, EpochAssetConfig};
use cg_mission_build::build_mission;
use crate::simulation_driver::{InputVerdict, SERVER_TICK_HZ, SimulationDriver};
use crate::projection::WorldProjection;
use cg_netproto::*;
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError as StdTrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const TICK_PERIOD: Duration = Duration::from_nanos(1_000_000_000 / SERVER_TICK_HZ);
/// World-projection cadence: every sixth simulation tick (10 Hz). Object
/// entries are complete states, so clients do not need intermediate sim ticks.
const WORLD_UPDATE_EVERY_TICKS: u64 = 6;
/// Input-acknowledgement cadence: every third simulation tick (20 Hz), with
/// additional emission whenever a lane frontier changes.
const INPUT_ACK_EVERY_TICKS: u64 = 3;
/// One-shot events repeat in heartbeat updates for roughly one second. Clients
/// deduplicate by stable event id, while loss of every copy still resolves
/// through the normal sequence-gap/resync path.
const EVENT_REPEAT_TICKS: u64 = SERVER_TICK_HZ;
/// Minimum epoch time between targeted baselines requested by one slot. TCP
/// chunks are reliable but potentially large; this bound prevents a malformed
/// or hostile peer from turning resync requests into a sim-thread DoS while
/// still recovering ordinary loss within a few seconds.
const TARGETED_BASELINE_MIN_INTERVAL_TICKS: u64 = SERVER_TICK_HZ * 5;
/// Refresh keyframe cadence: twenty seconds of epoch time.
const BASELINE_REFRESH_TICKS: u64 = SERVER_TICK_HZ * 20;
/// Baseline TCP chunks are deliberately far below both the transport frame
/// ceiling and any datagram-sized path; TCP reliability does not make giant
/// head-of-line-blocking messages desirable.
const BASELINE_CHUNK_PAYLOAD: usize = 1024;
/// Epoch input queue bound. Saturation drops the newest input, never blocks
/// the lobby's socket handlers.
const EPOCH_QUEUE_CAP: usize = 2048;
/// Separate bound for lifecycle/recovery control. Keeping this queue
/// independent of input traffic is what prevents an input flood from
/// delaying departure, rejoin, baseline, or resync messages.
const CRITICAL_QUEUE_CAP: usize = 128;
/// Maximum input messages consumed before one simulation step. This is far
/// above legitimate input traffic but small enough that a flood cannot spend
/// the entire tick inside policy bookkeeping.
const INPUT_DRAIN_CAP: usize = 256;
/// Critical control is drained before input every tick. Its smaller cap is
/// still far above legitimate lifecycle/recovery traffic.
const CRITICAL_DRAIN_CAP: usize = CRITICAL_QUEUE_CAP;
/// Maximum decoded or malformed input messages accepted from one lane before
/// one simulation step. Legitimate input is roughly one sample/tick plus edge
/// retransmission; eight gives loss recovery generous headroom while keeping
/// a hostile peer below a small fixed CPU budget.
const MAX_INPUT_MESSAGES_PER_LANE_TICK: u32 = 8;
/// Bounded epoch→lobby bridge. At ordinary cadence this is minutes of headroom;
/// saturation is handled by dropping obsolete transforms and retaining events.
const OUTBOUND_QUEUE_CAP: usize = 4096;
/// Maximum stable-id events held in the one-second repetition window.
const RETAINED_EVENT_CAP: usize = 1024;
/// Stats emission cadence: every two seconds of epoch time.
const STATS_EVERY_TICKS: u64 = SERVER_TICK_HZ * 2;

/// Packet/byte accounting for one world-delta stream class. Byte counts are
/// canonical world-delta payload bytes (including object/lane/event entries
/// and the mission trailer), before the three-byte server frame envelope.
/// Event counters are included in the stream totals and broken out because
/// repeated lifecycle/effect copies can dominate otherwise small heartbeats.
#[derive(Debug, Clone, Default, Serialize)]
pub struct WorldStreamStats {
    pub packets: u64,
    pub bytes: u64,
    pub continuation_packets: u64,
    pub continuation_bytes: u64,
    pub event_copies: u64,
    pub event_bytes: u64,
    pub max_burst_packets: u64,
    pub max_burst_bytes: u64,
}

/// Chunked baseline emission accounting. `emissions` counts complete baseline
/// messages; `max_chunks` is the largest single baseline burst.
#[derive(Debug, Clone, Default, Serialize)]
pub struct BaselineStreamStats {
    pub emissions: u64,
    pub chunks: u64,
    pub bytes: u64,
    pub max_chunks: u64,
}

/// Actual server→client delivery accounting collected at the lobby transport
/// edge. Byte counts include the three-byte frame envelope. Rate fields cover
/// the interval since the previous epoch stats snapshot.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ClientTransportStats {
    pub slot: u8,
    pub udp_packets: u64,
    pub udp_bytes: u64,
    pub tcp_frames: u64,
    pub tcp_bytes: u64,
    pub coherent_updates: WorldStreamStats,
    pub ordnance_priority_updates: WorldStreamStats,
    pub lane_priority_updates: WorldStreamStats,
    pub input_ack_packets: u64,
    pub input_ack_bytes: u64,
    pub baseline_chunks: u64,
    pub baseline_bytes: u64,
    pub udp_send_errors: u64,
    pub tcp_queue_drops: u64,
    pub current_tcp_queue_depth: usize,
    pub max_tcp_queue_depth: usize,
    pub window_seconds: f64,
    pub udp_packets_per_second: f64,
    pub udp_bytes_per_second: f64,
    pub tcp_bytes_per_second: f64,
}

/// Periodic game-epoch health telemetry. Diagnostic only; nothing here is
/// read by the simulation.
#[derive(Debug, Clone, Serialize)]
pub struct GameEpochStats {
    pub tick: u64,
    pub journal_rows: usize,
    pub pending_inputs: usize,
    pub input_drops: u64,
    pub critical_control_drops: u64,
    pub invalid_inputs: u64,
    pub malformed_inputs: u64,
    pub conflicting_inputs: u64,
    pub wrong_epoch_inputs: u64,
    pub duplicate_inputs: u64,
    pub obsolete_continuous_inputs: u64,
    pub rate_limited_inputs: u64,
    pub tick_overruns: u64,
    pub max_step_micros: u64,
    pub resync_requests: u64,
    pub baseline_acks: u64,
    pub update_seq: u64,
    pub update_packets: u64,
    pub update_bytes: u64,
    pub coherent_updates: WorldStreamStats,
    pub ordnance_priority_updates: WorldStreamStats,
    pub lane_priority_updates: WorldStreamStats,
    pub baseline_chunks: u64,
    pub baseline_bytes: u64,
    pub baseline_broadcast: BaselineStreamStats,
    pub baseline_recovery: BaselineStreamStats,
    pub input_acks_sent: u64,
    pub event_copies_sent: u64,
    pub event_bytes_sent: u64,
    pub outbound_drops: u64,
    pub coalesced_transforms: u64,
    pub dropped_events: u64,
    pub retained_events: usize,
    /// Actual per-client delivery measured by the lobby transport edge. The
    /// epoch itself emits broadcast streams once, so this vector is attached
    /// when the lobby stores the stats snapshot.
    pub transport_clients: Vec<ClientTransportStats>,
}

/// Messages into the game-epoch thread.
pub enum GameEpochMsg {
    Input { slot: u8, input: Input },
    /// Malformed input that could not decode far enough to trust its fields.
    InvalidInput { slot: u8 },
    Departed { slot: u8, lifecycle_seq: u64 },
    Rejoined { slot: u8, lifecycle_seq: u64 },
    BaselineAck { slot: u8, ack: BaselineAck },
    ResyncReq { slot: u8, request: ResyncRequest },
    Stop,
}

/// Messages out of the epoch thread, forwarded by the lobby bridge task.
pub enum GameEpochEvent {
    /// Per-client input acknowledgement frontier.
    InputAck { slot: u8, ack: InputAck },
    /// A complete chunked baseline. `slot None` is broadcast; `Some` is a
    /// targeted resync reply.
    Baseline { slot: Option<u8>, chunks: Vec<BaselineChunk> },
    /// One or more bounded world-update datagrams. Entries were split before
    /// leaving the epoch, so the bridge never needs to understand entry
    /// boundaries.
    WorldDeltaPackets(Vec<WorldDelta>),
    /// The authoritative sim reached a terminal mission outcome. The lobby
    /// owns the debrief grace delay and reset/rematch lifecycle.
    Terminal { epoch: u32, tick: u64, mission_state: i32 },
    Stats(GameEpochStats),
    Failed(String),
}

/// Cloneable epoch control handle used by lobby frame handlers.
#[derive(Clone)]
pub struct GameEpoch {
    pub lane_slots: Vec<u8>,
    pub epoch: u32,
    in_tx: SyncSender<GameEpochMsg>,
    critical_tx: SyncSender<GameEpochMsg>,
    dropped_inputs: Arc<AtomicU64>,
    critical_control_drops: Arc<AtomicU64>,
    tick: Arc<AtomicU64>,
}

impl GameEpoch {
    /// Count of completed authoritative simulation steps. This is diagnostic
    /// and lifecycle metadata for late-join START frames; it is never an input
    /// ordering barrier.
    pub fn current_tick(&self) -> u64 {
        self.tick.load(Ordering::Relaxed)
    }

    pub fn submit_input(&self, slot: u8, input: Input) {
        match self.in_tx.try_send(GameEpochMsg::Input { slot, input }) {
            Ok(()) => {}
            Err(StdTrySendError::Full(_)) => {
                self.dropped_inputs.fetch_add(1, Ordering::Relaxed);
            }
            Err(StdTrySendError::Disconnected(_)) => {}
        }
    }

    pub fn note_invalid_input(&self, slot: u8) {
        let _ = self.in_tx.try_send(GameEpochMsg::InvalidInput { slot });
    }

    pub fn mark_departed(&self, slot: u8, lifecycle_seq: u64) {
        self.send_critical(GameEpochMsg::Departed { slot, lifecycle_seq });
    }

    pub fn mark_rejoined(&self, slot: u8, lifecycle_seq: u64) {
        self.send_critical(GameEpochMsg::Rejoined { slot, lifecycle_seq });
    }

    pub fn note_baseline_ack(&self, slot: u8, ack: BaselineAck) {
        self.send_critical(GameEpochMsg::BaselineAck { slot, ack });
    }

    pub fn request_resync(&self, slot: u8, request: ResyncRequest) {
        self.send_critical(GameEpochMsg::ResyncReq { slot, request });
    }

    pub fn stop(&self) {
        self.send_critical(GameEpochMsg::Stop);
    }

    /// Critical lifecycle/recovery control uses a small channel that is
    /// drained before input every epoch tick. Producers remain nonblocking:
    /// a critical-control flood drops the newest control message and is
    /// counted, but it cannot create one thread per message or be starved
    /// by input traffic.
    fn send_critical(&self, message: GameEpochMsg) {
        match self.critical_tx.try_send(message) {
            Ok(()) | Err(StdTrySendError::Disconnected(_)) => {}
            Err(StdTrySendError::Full(_)) => {
                self.critical_control_drops.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Spawn the game-epoch thread. Construction happens on that thread; a
/// failure is reported as [`GameEpochEvent::Failed`].
pub fn spawn(
    config: EpochAssetConfig,
) -> (GameEpoch, tokio::sync::mpsc::Receiver<GameEpochEvent>) {
    let (in_tx, in_rx) = sync_channel::<GameEpochMsg>(EPOCH_QUEUE_CAP);
    let (critical_tx, critical_rx) = sync_channel::<GameEpochMsg>(CRITICAL_QUEUE_CAP);
    let dropped_inputs = Arc::new(AtomicU64::new(0));
    let critical_control_drops = Arc::new(AtomicU64::new(0));
    let tick = Arc::new(AtomicU64::new(0));
    let (out_tx, out_rx) = tokio::sync::mpsc::channel::<GameEpochEvent>(OUTBOUND_QUEUE_CAP);
    let lane_slots = config.lane_slots.clone();
    let epoch = config.epoch;
    let thread_drops = dropped_inputs.clone();
    let thread_critical_drops = critical_control_drops.clone();
    let thread_tick = tick.clone();
    std::thread::Builder::new()
        .name(format!("game-epoch-{}", config.epoch))
        .spawn(move || {
            run(
                config,
                in_rx,
                critical_rx,
                out_tx,
                thread_drops,
                thread_critical_drops,
                thread_tick,
            )
        })
        .expect("spawn game-epoch thread");
    (
        GameEpoch {
            lane_slots,
            epoch,
            in_tx,
            critical_tx,
            dropped_inputs,
            critical_control_drops,
            tick,
        },
        out_rx,
    )
}

#[derive(Default)]
struct OutputMeter {
    outbound_drops: u64,
    coalesced_transforms: u64,
    dropped_events: u64,
    update_packets: u64,
    update_bytes: u64,
    coherent_updates: WorldStreamStats,
    ordnance_priority_updates: WorldStreamStats,
    lane_priority_updates: WorldStreamStats,
    baseline_chunks: u64,
    baseline_bytes: u64,
    baseline_broadcast: BaselineStreamStats,
    baseline_recovery: BaselineStreamStats,
    input_acks_sent: u64,
    event_copies_sent: u64,
    event_bytes_sent: u64,
}

impl OutputMeter {
    fn new() -> Self {
        Self::default()
    }
}

#[derive(Clone, Copy)]
enum WorldStreamKind {
    Coherent,
    OrdnancePriority,
    LanePriority,
}

fn world_stream_kind(packet: &WorldDelta) -> WorldStreamKind {
    if packet.flags & WORLD_DELTA_FLAG_ORDNANCE_PRIORITY != 0 {
        WorldStreamKind::OrdnancePriority
    } else if packet.flags & WORLD_DELTA_FLAG_LANE_PRIORITY != 0 {
        WorldStreamKind::LanePriority
    } else {
        WorldStreamKind::Coherent
    }
}

fn world_stream_mut<'a>(meter: &'a mut OutputMeter, kind: WorldStreamKind) -> &'a mut WorldStreamStats {
    match kind {
        WorldStreamKind::Coherent => &mut meter.coherent_updates,
        WorldStreamKind::OrdnancePriority => &mut meter.ordnance_priority_updates,
        WorldStreamKind::LanePriority => &mut meter.lane_priority_updates,
    }
}

fn world_delta_encoded_len(packet: &WorldDelta) -> usize {
    WORLD_DELTA_HEADER_LEN
        + MISSION_TRAILER_LEN
        + packet.objects.len() * OBJECT_ENTRY_LEN
        + packet.lanes.len() * LANE_ENTRY_LEN
        + packet.events.iter().map(event_encoded_len).sum::<usize>()
}

fn lane_for_slot(config: &EpochAssetConfig, slot: u8) -> Option<usize> {
    config.lane_slots.iter().position(|lane_slot| *lane_slot == slot)
}

fn targeted_baseline_due(last: &mut HashMap<u8, u64>, slot: u8, tick: u64) -> bool {
    let due = last
        .get(&slot)
        .map(|sent_tick| tick.saturating_sub(*sent_tick) >= TARGETED_BASELINE_MIN_INTERVAL_TICKS)
        .unwrap_or(true);
    if due {
        last.insert(slot, tick);
    }
    due
}

/// Per-lane `(continuous, edge)` applied-input frontier pairs at the
/// driver's current applied tick. Projected into every lane entry so each
/// client rebase uses frontiers coherent with the snapshot's own tick.
fn lane_input_frontiers(driver: &SimulationDriver) -> Vec<(u32, u32)> {
    driver
        .ack_states()
        .iter()
        .map(|state| (state.continuous_input_seq_applied, state.newest_edge_seq_applied))
        .collect()
}

/// Target/fire-control lane state whose freshness directly affects client
/// cannon, rocket, and pilot-controlled navigation-cue presentation. Servo
/// positions themselves are predicted locally once these commanded lanes are
/// known, so routine per-tick servo motion deliberately does not qualify here.
#[derive(Clone, PartialEq)]
struct LaneFireControlState {
    selected_weapon: u8,
    active_waypoint: usize,
    current_target: Option<cg_core::ObjectId>,
    tracking_x: i64,
    tracking_z: i64,
    tracking_alt: i64,
    tracking_valid: u8,
    desired_gun_azimuth: i32,
    desired_gun_elevation: i32,
    desired_rocket_pitch: i32,
    desired_rocket_yaw: i32,
}

fn lane_fire_control_states(sim: &cg_core::Sim) -> Vec<LaneFireControlState> {
    sim.player_slots
        .iter()
        .map(|lane| {
            let dynamics = lane
                .object
                .and_then(|id| sim.objects.get(id))
                .map(|object| object.dynamics)
                .unwrap_or_default();
            LaneFireControlState {
                selected_weapon: lane.selected_weapon.index() as u8,
                active_waypoint: lane.active_waypoint,
                current_target: lane.current_target,
                tracking_x: lane.owner_target_tracking.x,
                tracking_z: lane.owner_target_tracking.z,
                tracking_alt: lane.owner_target_tracking.y,
                tracking_valid: lane.owner_target_tracking.valid,
                desired_gun_azimuth: dynamics.desired_gun_azimuth,
                desired_gun_elevation: dynamics.desired_gun_elevation,
                desired_rocket_pitch: dynamics.desired_rocket_pitch_offset,
                desired_rocket_yaw: dynamics.desired_rocket_yaw_offset,
            }
        })
        .collect()
}

fn emit_world_packets(
    out_tx: &tokio::sync::mpsc::Sender<GameEpochEvent>,
    projection: &mut WorldProjection,
    packets: Vec<WorldDelta>,
    meter: &mut OutputMeter,
) {
    // Account for the authoritative stream before it reaches the bounded
    // bridge queue. Event copies are deliberately *not* rescued on overflow:
    // the epoch independently repeats its one-second stable-id window in later
    // heartbeats, while requeueing copies here would duplicate those ids.
    if let Some(first) = packets.first() {
        let burst_packets = packets.len() as u64;
        let burst_bytes = packets.iter().map(world_delta_encoded_len).sum::<usize>() as u64;
        let stream = world_stream_mut(meter, world_stream_kind(first));
        stream.max_burst_packets = stream.max_burst_packets.max(burst_packets);
        stream.max_burst_bytes = stream.max_burst_bytes.max(burst_bytes);
    }
    for packet in &packets {
        let payload_len = world_delta_encoded_len(packet) as u64;
        let event_bytes = packet.events.iter().map(event_encoded_len).sum::<usize>() as u64;
        meter.update_packets += 1;
        meter.event_copies_sent += packet.events.len() as u64;
        meter.event_bytes_sent += event_bytes;
        meter.update_bytes += payload_len;
        let stream = world_stream_mut(meter, world_stream_kind(packet));
        stream.packets += 1;
        stream.bytes += payload_len;
        stream.event_copies += packet.events.len() as u64;
        stream.event_bytes += event_bytes;
        if packet.flags & WORLD_DELTA_FLAG_CONTINUATION != 0 {
            stream.continuation_packets += 1;
            stream.continuation_bytes += payload_len;
        }
    }
    match out_tx.try_send(GameEpochEvent::WorldDeltaPackets(packets)) {
        Ok(()) => {}
        Err(tokio::sync::mpsc::error::TrySendError::Full(event)) => {
            meter.outbound_drops += 1;
            if let GameEpochEvent::WorldDeltaPackets(packets) = event {
                // Transforms and lane states may be coalesced under
                // backpressure, but object suppression must not believe an
                // unsent state reached clients: forgetting those identities
                // re-emits complete successor states on the next projection.
                for packet in &packets {
                    projection.forget_object_entries(packet.objects.iter());
                }
                for packet in packets {
                    meter.coalesced_transforms += packet.objects.len() as u64 + packet.lanes.len() as u64;
                }
            }
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {}
    }
}

fn split_and_emit_world_delta(
    out_tx: &tokio::sync::mpsc::Sender<GameEpochEvent>,
    projection: &mut WorldProjection,
    delta: WorldDelta,
    meter: &mut OutputMeter,
) {
    match split_world_delta(&delta, 1200) {
        Ok(mut packets) => {
            // Every datagram receives its own stream sequence, including
            // continuation packets produced from one update tick.
            let base = projection.update_seq;
            for (index, packet) in packets.iter_mut().enumerate() {
                packet.update_seq = base + index as u64;
            }
            projection.update_seq = base + packets.len().saturating_sub(1) as u64;
            emit_world_packets(out_tx, projection, packets, meter);
        }
        Err(_) => {
            meter.outbound_drops += 1;
            projection.forget_object_entries(delta.objects.iter());
            // Packet splitting never subdivides an event. These events already
            // remain in the one-second repetition window, so a rejected update
            // only loses this copy; no requeue is needed (and requeueing would
            // duplicate the stable ids).
        }
    }
}

fn emit_baseline(
    out_tx: &tokio::sync::mpsc::Sender<GameEpochEvent>,
    _projection: &WorldProjection,
    epoch: u32,
    server_tick: u64,
    baseline: &WorldBaseline,
    slot: Option<u8>,
    meter: &mut OutputMeter,
) {
    let payload = match encode_world_baseline(baseline) {
        Ok(payload) => payload,
        Err(_) => return,
    };
    let chunks = match make_baseline_chunks(
        epoch,
        baseline.baseline_id,
        server_tick,
        &payload,
        BASELINE_CHUNK_PAYLOAD,
    ) {
        Ok(chunks) => chunks,
        Err(_) => return,
    };
    let chunk_count = chunks.len() as u64;
    let byte_count = chunks
        .iter()
        .map(|chunk| (BASELINE_CHUNK_HEADER_LEN + chunk.payload_chunk.len()) as u64)
        .sum::<u64>();
    meter.baseline_chunks += chunk_count;
    meter.baseline_bytes += byte_count;
    let stream = if slot.is_some() {
        &mut meter.baseline_recovery
    } else {
        &mut meter.baseline_broadcast
    };
    stream.emissions += 1;
    stream.chunks += chunk_count;
    stream.bytes += byte_count;
    stream.max_chunks = stream.max_chunks.max(chunk_count);
    if out_tx.try_send(GameEpochEvent::Baseline { slot, chunks }).is_err() {
        meter.outbound_drops += 1;
    }
}

/// Collect one tick's bounded control work. Lifecycle/recovery messages are
/// taken from their own queue first; ordinary input is drained only after
/// that priority batch and under its own per-tick cap.
fn drain_epoch_messages(
    in_rx: &Receiver<GameEpochMsg>,
    critical_rx: &Receiver<GameEpochMsg>,
    queued: &mut Vec<GameEpochMsg>,
) {
    queued.clear();
    queued.reserve(CRITICAL_DRAIN_CAP + INPUT_DRAIN_CAP);
    for _ in 0..CRITICAL_DRAIN_CAP {
        match critical_rx.try_recv() {
            Ok(message) => queued.push(message),
            Err(_) => break,
        }
    }
    for _ in 0..INPUT_DRAIN_CAP {
        match in_rx.try_recv() {
            Ok(message) => queued.push(message),
            Err(_) => break,
        }
    }
}

fn run(
    config: EpochAssetConfig,
    in_rx: Receiver<GameEpochMsg>,
    critical_rx: Receiver<GameEpochMsg>,
    out_tx: tokio::sync::mpsc::Sender<GameEpochEvent>,
    dropped_inputs: Arc<AtomicU64>,
    critical_control_drops: Arc<AtomicU64>,
    shared_tick: Arc<AtomicU64>,
) {
    let result = build_epoch_vfs(&config).and_then(|(mut vfs, stem)| {
        build_mission(&mut vfs, &stem, &config.options)
            .map_err(|error| format!("{stem}: {error}"))
    });
    let mut build = match result {
        Ok(build) => build,
        Err(error) => {
            let _ = out_tx.try_send(GameEpochEvent::Failed(error));
            return;
        }
    };
    for (lane, loadout) in config.lane_loadouts.iter().enumerate() {
        if let Some(stores) = loadout {
            build.sim.set_player_slot_loadout(lane, *stores, config.ammo_multiplier);
        }
    }

    let mut driver = SimulationDriver::new(build, config.epoch, &config.death_policy);
    let mut projection = WorldProjection::new();
    let mut meter = OutputMeter::new();
    let mut baseline_acks: HashMap<u8, (u32, u64)> = HashMap::new();
    let mut resync_requests = 0u64;
    let mut invalid_inputs = 0u64;
    let mut malformed_inputs = 0u64;
    let mut conflicting_inputs = 0u64;
    let mut wrong_epoch_inputs = 0u64;
    let mut duplicate_inputs = 0u64;
    let mut obsolete_continuous_inputs = 0u64;
    let mut rate_limited_inputs = 0u64;
    let mut lane_input_messages = vec![0u32; driver.player_count()];
    // Lane departure/rejoin ordering is causal in the lobby but not ordered
    // across independent producers in this channel. Keep only the newest
    // lifecycle token per slot so a stale departure cannot neutralize a
    // replacement occupant after overtaking that replacement's rejoin.
    let mut lifecycle_frontiers: HashMap<u8, u64> = HashMap::new();
    let mut retained_events = VecDeque::new();
    let mut last_targeted_baseline: HashMap<u8, u64> = HashMap::new();
    let mut terminal_notified = false;
    let mut tick_overruns = 0u64;
    let mut max_step_micros = 0u64;

    // The initial key baseline is emitted before START traffic can settle:
    // it contains the constructed world at tick zero and seeds object-change
    // suppression, so construction lifecycle noise is not replayed as events.
    let initial_frontiers = lane_input_frontiers(&driver);
    let baseline = projection.project_baseline(&mut driver.sim, config.epoch, 0, &initial_frontiers);
    emit_baseline(
        &out_tx,
        &projection,
        config.epoch,
        0,
        &baseline,
        None,
        &mut meter,
    );

    let mut last_ack_frontiers = Vec::<crate::simulation_driver::LaneAckState>::new();
    let mut last_lane_fire_control_states = lane_fire_control_states(&driver.sim);
    let mut next_tick = Instant::now();
    let mut queued_messages = Vec::with_capacity(CRITICAL_DRAIN_CAP + INPUT_DRAIN_CAP);
    loop {
        let iteration_start = Instant::now();
        let mut stop = false;
        // Both queues are bounded, but producers may refill them while this
        // drain runs. Critical control is serviced first; the combined cap
        // keeps one iteration's bookkeeping bounded before the fixed tick.
        drain_epoch_messages(&in_rx, &critical_rx, &mut queued_messages);
        for message in queued_messages.drain(..) {
            match message {
                GameEpochMsg::Input { slot, input } => {
                    let lane = lane_for_slot(&config, slot);
                    let rate_limited = lane
                        .and_then(|lane| lane_input_messages.get_mut(lane))
                        .map(|count| {
                            if *count >= MAX_INPUT_MESSAGES_PER_LANE_TICK {
                                true
                            } else {
                                *count += 1;
                                false
                            }
                        })
                        .unwrap_or(false);
                    if rate_limited {
                        rate_limited_inputs += 1;
                    } else if input.flags & !INPUT_FLAG_EDGE_SEQUENCE != 0 {
                        // Unknown flag bits are malformed input, not a reason
                        // to trust the record. The defined edge-sequence bit
                        // was already cross-checked against the packed record
                        // by the shared wire decoder.
                        invalid_inputs += 1;
                        malformed_inputs += 1;
                        driver.note_invalid_input(lane);
                    } else {
                        match lane {
                            Some(lane) if input.epoch == config.epoch => {
                                match driver.submit_input(lane, input.input_seq, input.record) {
                                    InputVerdict::Invalid(_) => {
                                        invalid_inputs += 1;
                                        conflicting_inputs += 1;
                                    }
                                    InputVerdict::Duplicate => duplicate_inputs += 1,
                                    InputVerdict::ObsoleteContinuous => {
                                        obsolete_continuous_inputs += 1
                                    }
                                    InputVerdict::Accepted
                                    | InputVerdict::IgnoredDeparted => {}
                                }
                            }
                            Some(lane) => {
                                invalid_inputs += 1;
                                wrong_epoch_inputs += 1;
                                driver.note_invalid_input(Some(lane));
                            }
                            None => {
                                invalid_inputs += 1;
                                driver.note_invalid_input(None);
                            }
                        }
                    }
                }
                GameEpochMsg::InvalidInput { slot } => {
                    let lane = lane_for_slot(&config, slot);
                    let rate_limited = lane
                        .and_then(|lane| lane_input_messages.get_mut(lane))
                        .map(|count| {
                            if *count >= MAX_INPUT_MESSAGES_PER_LANE_TICK {
                                true
                            } else {
                                *count += 1;
                                false
                            }
                        })
                        .unwrap_or(false);
                    if rate_limited {
                        rate_limited_inputs += 1;
                    } else {
                        invalid_inputs += 1;
                        malformed_inputs += 1;
                        driver.note_invalid_input(lane);
                    }
                }
                GameEpochMsg::Departed { slot, lifecycle_seq } => {
                    let frontier = lifecycle_frontiers.entry(slot).or_insert(0);
                    if lifecycle_seq > *frontier {
                        *frontier = lifecycle_seq;
                        if let Some(lane) = lane_for_slot(&config, slot) {
                            driver.mark_slot_departed(lane);
                        }
                    }
                }
                GameEpochMsg::Rejoined { slot, lifecycle_seq } => {
                    let frontier = lifecycle_frontiers.entry(slot).or_insert(0);
                    if lifecycle_seq > *frontier {
                        *frontier = lifecycle_seq;
                        if let Some(lane) = lane_for_slot(&config, slot) {
                            driver.reset_slot_for_rejoin(lane);
                        }
                    }
                }
                GameEpochMsg::BaselineAck { slot, ack } => {
                    if ack.epoch == config.epoch {
                        baseline_acks.insert(slot, (ack.baseline_id, ack.applied_server_tick));
                        if ack.baseline_id != projection.baseline_id
                            && targeted_baseline_due(&mut last_targeted_baseline, slot, driver.tick)
                        {
                            // An acknowledgement for a stale keyframe means the
                            // requester is not anchored on the stream's current
                            // baseline id. A complete targeted snapshot repairs
                            // that replica without forcing every healthy client
                            // through a server-wide rebase.
                            // `driver.tick` is the count of completed steps;
                            // the state currently visible before this drain's
                            // step is the last applied tick, not that next-
                            // tick counter.
                            let recovery_tick = driver.tick.saturating_sub(1);
                            let baseline =
                                projection.project_recovery_baseline(&driver.sim, config.epoch, recovery_tick, &lane_input_frontiers(&driver));
                            emit_baseline(
                                &out_tx,
                                &projection,
                                config.epoch,
                                recovery_tick,
                                &baseline,
                                Some(slot),
                                &mut meter,
                            );
                        }
                    } else if targeted_baseline_due(&mut last_targeted_baseline, slot, driver.tick) {
                        // The peer is explicitly reporting another epoch. There is
                        // no migration path in v1, but a fresh bounded keyframe is
                        // still the correct stale-state reset response.
                        let recovery_tick = driver.tick.saturating_sub(1);
                        let baseline =
                            projection.project_recovery_baseline(&driver.sim, config.epoch, recovery_tick, &lane_input_frontiers(&driver));
                        emit_baseline(
                            &out_tx,
                            &projection,
                            config.epoch,
                            recovery_tick,
                            &baseline,
                            Some(slot),
                            &mut meter,
                        );
                    }
                }
                GameEpochMsg::ResyncReq { slot, request } => {
                    resync_requests += 1;
                    // Even an epoch-mismatch request is answered with the
                    // current epoch's baseline: that is the only recoverable
                    // authoritative state the server owns for this connection.
                    let _ = request;
                    if targeted_baseline_due(&mut last_targeted_baseline, slot, driver.tick) {
                        let recovery_tick = driver.tick.saturating_sub(1);
                        let baseline = projection.project_recovery_baseline(&driver.sim, config.epoch, recovery_tick, &lane_input_frontiers(&driver));
                        emit_baseline(
                            &out_tx,
                            &projection,
                            config.epoch,
                            recovery_tick,
                            &baseline,
                            // Recovery is complete and therefore does not need
                            // to advance the server-wide baseline generation or
                            // rebase healthy replicas.
                            Some(slot),
                            &mut meter,
                        );
                    }
                }
                GameEpochMsg::Stop => {
                    stop = true;
                    break;
                }
            }
        }
        if stop {
            return;
        }

        let _records = driver.step();
        shared_tick.store(driver.tick, Ordering::Relaxed);
        // The per-lane flood budget covers all messages drained before this
        // simulation step. Reset only after the step boundary; resetting
        // before stepping would erase the counts before the next drain and
        // make the limiter a no-op.
        lane_input_messages.fill(0);
        let applied_tick = driver.tick - 1;
        if !terminal_notified && driver.sim.mission_ended() {
            // Terminal lifecycle is not obsolete state like a transform. Retry
            // on subsequent ticks when the bounded bridge queue is transiently
            // full rather than blocking the authoritative simulation.
            terminal_notified = out_tx
                .try_send(GameEpochEvent::Terminal {
                    epoch: config.epoch,
                    tick: applied_tick,
                    mission_state: driver.sim.mission_state,
                })
                .is_ok();
        }
        // Drain presentation/lifecycle output every simulation tick. Stable-id
        // events stay in a one-second repetition window, so loss of one UDP
        // heartbeat does not erase a one-shot sound/effect/phase edge. Expired
        // events have already been repeated in several independent datagrams.
        let tick_events = projection.drain_events(&mut driver.sim, applied_tick);
        let ordnance_spawns: Vec<ObjectRef> = tick_events
            .iter()
            .filter(|event| event.kind == event_kind::LIFECYCLE_ALLOCATED)
            .filter(|event| {
                behavior_from_wire(event.a as u8)
                    .map(|behavior| behavior.is_ordnance())
                    .unwrap_or(false)
            })
            .map(|event| event.object)
            .collect();
        if !ordnance_spawns.is_empty() {
            // Fast ordnance cannot wait for the next six-tick coherent world
            // snapshot: even on a clean link that phase-dependent queueing adds
            // most of the visible trigger-to-tracer latency. Emit only the
            // newborn ordnance states plus this tick's events as a supplementary
            // fragment; lane/mission coherence and interpolation-clock ownership
            // remain with the ordinary heartbeat stream.
            if let Some(delta) = projection.project_ordnance_spawn_delta(
                &driver.sim,
                config.epoch,
                applied_tick,
                &ordnance_spawns,
                tick_events.clone(),
            ) {
                split_and_emit_world_delta(&out_tx, &mut projection, delta, &mut meter);
            }
        }
        for event in tick_events {
            if retained_events.len() >= RETAINED_EVENT_CAP {
                meter.dropped_events += 1;
            } else {
                retained_events.push_back(event);
            }
        }
        while retained_events
            .front()
            .is_some_and(|event| event.server_tick.saturating_add(EVENT_REPEAT_TICKS) < applied_tick)
        {
            retained_events.pop_front();
        }

        // Input acknowledgements are emitted when a lane frontier changes and
        // at a fixed 20 Hz cadence. This gives edge retransmission a timely
        // frontier without coupling acknowledgement loss recovery to the
        // slower 10 Hz complete-state world cadence.
        let ack_states = driver.ack_states();
        for (lane, state) in ack_states.iter().copied().enumerate() {
            let Some(&slot) = config.lane_slots.get(lane) else { continue };
            let ack = InputAck {
                codec_version: CODEC_VERSION,
                epoch: config.epoch,
                server_tick: applied_tick,
                newest_input_seq_seen: state.newest_input_seq_seen,
                newest_edge_seq_applied: state.newest_edge_seq_applied,
                continuous_input_seq_applied: state.continuous_input_seq_applied,
                dropped_invalid_inputs: state.dropped_invalid_inputs,
            };
            let changed = last_ack_frontiers.get(lane) != Some(&state);
            if changed || applied_tick % INPUT_ACK_EVERY_TICKS == 0 {
                if out_tx.try_send(GameEpochEvent::InputAck { slot, ack }).is_err() {
                    meter.outbound_drops += 1;
                } else {
                    meter.input_acks_sent += 1;
                }
            }
            if lane >= last_ack_frontiers.len() {
                last_ack_frontiers.resize(lane + 1, state);
            } else {
                last_ack_frontiers[lane] = state;
            }
        }

        let lane_fire_control_states = lane_fire_control_states(&driver.sim);
        let changed_fire_control_lanes: Vec<usize> = lane_fire_control_states
            .iter()
            .zip(last_lane_fire_control_states.iter())
            .enumerate()
            .filter_map(|(lane, (current, last))| (current != last).then_some(lane))
            .collect();
        if !changed_fire_control_lanes.is_empty() {
            // Fire-control commands, target-lock presentation, and waypoint
            // cursor progression change on oracle visibility/input quanta rather
            // than on the phase-aligned six-tick object heartbeat. Waiting for
            // that heartbeat adds up to five ticks of avoidable cannon/rocket
            // servo-command or pilot navigation-cue latency. Emit only lanes
            // whose authoritative command channels actually changed; ordinary
            // per-tick servo chase remains client-predicted and costs no
            // bandwidth. This fragment is supplementary: it neither projects
            // the non-player object world nor re-anchors the client's remote
            // interpolation clock.
            last_lane_fire_control_states = lane_fire_control_states;
            let delta = projection.project_lane_priority_delta(
                &driver.sim,
                config.epoch,
                applied_tick,
                &lane_input_frontiers(&driver),
                &changed_fire_control_lanes,
            );
            split_and_emit_world_delta(&out_tx, &mut projection, delta, &mut meter);
        }

        if applied_tick % WORLD_UPDATE_EVERY_TICKS == 0 {
            // Repeat every retained stable-id event. Clients deduplicate the
            // copies; the server does not infer successful UDP delivery merely
            // because the lobby bridge accepted one datagram for transmission.
            let events: Vec<WorldEvent> = retained_events.iter().cloned().collect();
            let mut delta = projection.project_delta(&driver.sim, config.epoch, applied_tick, events, &lane_input_frontiers(&driver));
            if delta.objects.is_empty() && delta.events.is_empty() {
                // Heartbeats still carry lane/HUD and mission trailer state;
                // no object entry is required when suppression removes all
                // object changes.
                delta.flags |= WORLD_DELTA_FLAG_HEARTBEAT;
            }
            split_and_emit_world_delta(&out_tx, &mut projection, delta, &mut meter);
        }

        if applied_tick % BASELINE_REFRESH_TICKS == 0 && applied_tick != 0 {
            let refresh_frontiers = lane_input_frontiers(&driver);
            let baseline = projection.project_baseline(&mut driver.sim, config.epoch, applied_tick, &refresh_frontiers);
            emit_baseline(
                &out_tx,
                &projection,
                config.epoch,
                applied_tick,
                &baseline,
                None,
                &mut meter,
            );
        }

        let step_micros = iteration_start.elapsed().as_micros() as u64;
        max_step_micros = max_step_micros.max(step_micros);
        if step_micros > TICK_PERIOD.as_micros() as u64 {
            tick_overruns += 1;
        }
        if applied_tick % STATS_EVERY_TICKS == 0 {
            let _ = out_tx.try_send(GameEpochEvent::Stats(GameEpochStats {
                tick: applied_tick,
                journal_rows: driver.journal_len(),
                pending_inputs: driver.pending_inputs(),
                input_drops: dropped_inputs.load(Ordering::Relaxed),
                critical_control_drops: critical_control_drops.load(Ordering::Relaxed),
                invalid_inputs,
                malformed_inputs,
                conflicting_inputs,
                wrong_epoch_inputs,
                duplicate_inputs,
                obsolete_continuous_inputs,
                rate_limited_inputs,
                tick_overruns,
                max_step_micros,
                resync_requests,
                baseline_acks: baseline_acks.len() as u64,
                update_seq: projection.update_seq,
                update_packets: meter.update_packets,
                update_bytes: meter.update_bytes,
                coherent_updates: meter.coherent_updates.clone(),
                ordnance_priority_updates: meter.ordnance_priority_updates.clone(),
                lane_priority_updates: meter.lane_priority_updates.clone(),
                baseline_chunks: meter.baseline_chunks,
                baseline_bytes: meter.baseline_bytes,
                baseline_broadcast: meter.baseline_broadcast.clone(),
                baseline_recovery: meter.baseline_recovery.clone(),
                input_acks_sent: meter.input_acks_sent,
                event_copies_sent: meter.event_copies_sent,
                event_bytes_sent: meter.event_bytes_sent,
                outbound_drops: meter.outbound_drops,
                coalesced_transforms: meter.coalesced_transforms,
                dropped_events: meter.dropped_events,
                retained_events: retained_events.len(),
                transport_clients: Vec::new(),
            }));
        }

        next_tick += TICK_PERIOD;
        let now = Instant::now();
        if next_tick > now {
            std::thread::sleep(next_tick - now);
        } else {
            next_tick = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn test_epoch() -> (
        GameEpoch,
        Receiver<GameEpochMsg>,
        Receiver<GameEpochMsg>,
        Arc<AtomicU64>,
        Arc<AtomicU64>,
    ) {
        let (in_tx, in_rx) = sync_channel(EPOCH_QUEUE_CAP);
        let (critical_tx, critical_rx) = sync_channel(CRITICAL_QUEUE_CAP);
        let dropped_inputs = Arc::new(AtomicU64::new(0));
        let critical_control_drops = Arc::new(AtomicU64::new(0));
        let epoch = GameEpoch {
            lane_slots: Vec::new(),
            epoch: 1,
            in_tx,
            critical_tx,
            dropped_inputs: dropped_inputs.clone(),
            critical_control_drops: critical_control_drops.clone(),
            tick: Arc::new(AtomicU64::new(0)),
        };
        (epoch, in_rx, critical_rx, dropped_inputs, critical_control_drops)
    }

    /// A completely full input queue cannot delay or spawn work for
    /// lifecycle/recovery control: the critical queue is drained first and
    /// input consumption remains separately capped.
    #[test]
    fn critical_control_drains_before_full_input_queue() {
        let (epoch, in_rx, critical_rx, dropped_inputs, _) = test_epoch();
        for seq in 1..=EPOCH_QUEUE_CAP as u32 {
            epoch.submit_input(0, Input::new(1, seq, [0; 8]));
        }
        epoch.submit_input(0, Input::new(1, EPOCH_QUEUE_CAP as u32 + 1, [0; 8]));
        assert_eq!(dropped_inputs.load(Ordering::Relaxed), 1);

        for seq in 1..=64 {
            epoch.mark_departed(0, seq);
        }
        epoch.note_baseline_ack(
            0,
            BaselineAck {
                codec_version: CODEC_VERSION,
                epoch: 1,
                baseline_id: 7,
                applied_server_tick: 12,
            },
        );
        epoch.request_resync(
            0,
            ResyncRequest {
                codec_version: CODEC_VERSION,
                epoch: 1,
                last_baseline_id: 7,
                highest_update_seq_seen: 44,
                reason: RESYNC_SEQUENCE_GAP,
            },
        );

        let mut queued = Vec::new();
        drain_epoch_messages(&in_rx, &critical_rx, &mut queued);
        assert_eq!(queued.len(), 66 + INPUT_DRAIN_CAP);
        assert!(
            queued[..66]
                .iter()
                .all(|message| !matches!(message, GameEpochMsg::Input { .. } | GameEpochMsg::InvalidInput { .. })),
            "critical control must precede every input message"
        );
        assert!(
            queued[66..]
                .iter()
                .all(|message| matches!(message, GameEpochMsg::Input { .. })),
            "the input drain cap must bound ordinary input work"
        );

        drain_epoch_messages(&in_rx, &critical_rx, &mut queued);
        assert_eq!(queued.len(), INPUT_DRAIN_CAP);
        assert!(queued.iter().all(|message| matches!(message, GameEpochMsg::Input { .. })));
    }

    /// The critical queue itself is bounded. Overflow is counted rather than
    /// translated into helper threads or an unbounded memory queue.
    #[test]
    fn critical_control_queue_is_bounded_and_counts_overflow() {
        let (epoch, in_rx, critical_rx, _, critical_drops) = test_epoch();
        for seq in 1..=(CRITICAL_QUEUE_CAP as u64 + 9) {
            epoch.mark_departed(0, seq);
        }
        assert_eq!(critical_drops.load(Ordering::Relaxed), 9);

        let mut queued = Vec::new();
        drain_epoch_messages(&in_rx, &critical_rx, &mut queued);
        assert_eq!(queued.len(), CRITICAL_DRAIN_CAP);
        assert!(queued.iter().all(|message| matches!(message, GameEpochMsg::Departed { .. })));
    }
}
