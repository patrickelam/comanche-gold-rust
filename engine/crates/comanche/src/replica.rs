//! Client-side authoritative world replica for multiplayer.
//!
//! The replica is a presentation data model, not a deterministic `Sim`
//! mirror. It stores generation-checked entity states received from the
//! server, deduplicates stable event IDs, and interpolates remote entities
//! from a small server-tick buffer. It never resolves gameplay, weapons,
//! collisions, damage, objectives, or mission outcome locally.

use cg_netproto::{
    behavior_from_wire, event_kind, WorldEvent, LaneState, ObjectState,
    WorldBaseline, WorldDelta, RESYNC_EPOCH_MISMATCH, RESYNC_MISSING_BASELINE,
    RESYNC_SEQUENCE_GAP,
};
use std::collections::{BTreeMap, VecDeque};

/// Remote entities are rendered this far behind the newest authoritative
/// server tick. World updates arrive six simulation ticks apart, so any
/// delay below six ticks leaves the presentation clock permanently beyond
/// the newest sample: every remote entity extrapolates continuously and
/// visibly steps back onto its sampled path each time an update arrives.
/// Twelve ticks (200 ms) spans two full update intervals, so one entirely
/// lost update still leaves a bracketing sample pair and ordinary motion
/// interpolates instead of extrapolating. The delay applies only to remote
/// presentation; ownship input response is predicted and unaffected.
pub(crate) const REMOTE_INTERPOLATION_DELAY_TICKS: f64 = 12.0;
/// Beyond the newest sample, velocity extrapolation is capped. Missing
/// packets therefore cannot freeze the world, but a permanently silent
/// server cannot run entities away unboundedly.
pub(crate) const REMOTE_EXTRAPOLATION_CAP_TICKS: f64 = 15.0;
/// Maximum correction applied to the remote presentation clock per displayed
/// quantum while slewing back onto newest minus the interpolation delay. An
/// instantaneous re-anchor is a sample-time discontinuity and therefore a
/// visible remote-object jump; this bounded slew keeps every sample continuous
/// while still recovering several ticks of drift per second.
const REMOTE_CLOCK_MAX_SLEW_TICKS_PER_QUANTUM: f64 = 0.125;
/// Number of presented quanta with no fresh heartbeat before the replica
/// requests a baseline resync. This is deliberately much longer than one
/// update gap: object entries are complete states, so isolated loss is not
/// corrupting and should only cost interpolation/extrapolation error.
pub(crate) const RECOVERY_UPDATE_GAP_TICKS: u64 = 30;
/// Stable event IDs retained for deduplication. The server repeats recent
/// events for roughly a second; this covers several repetitions plus jitter.
const EVENT_MEMORY: usize = 1024;
/// Per-entity transform samples retained for interpolation. Six-tick
/// heartbeats need only a few samples, but lane-priority fragments can carry
/// same-tick player objects much more densely for ownship rebasing. Sixteen
/// samples preserve at least the twelve-tick remote interpolation window even
/// when those supplementary player samples arrive once per tick.
const ENTITY_SAMPLE_MEMORY: usize = 16;
/// Presented quanta allowed for a missing update sequence to arrive out of
/// order before the replica treats its unique object entries as lost.
/// Thirty quanta is 500 ms at the shell cadence, far beyond the bounded
/// impairment profiles used for multiplayer validation.
const UPDATE_REORDER_WINDOW_QUANTA: u64 = 30;
/// Exact update-sequence duplicates are remembered for roughly a minute at
/// the initial 10 Hz update cadence without unbounded growth.
const UPDATE_SEQUENCE_MEMORY: usize = 512;
/// A single reordering episode must not allocate one entry per missing
/// sequence without bound. Large gaps are unrecoverable by reordering and
/// therefore trigger the same conservative baseline repair as an expired gap.
const PENDING_MISSING_UPDATE_CAP: usize = 256;

/// Why the client needs a fresh authoritative baseline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplicaResyncReason {
    MissingBaseline,
    EpochMismatch,
    SequenceGap,
}

impl ReplicaResyncReason {
    pub(crate) fn wire(self) -> u8 {
        match self {
            Self::MissingBaseline => RESYNC_MISSING_BASELINE,
            Self::EpochMismatch => RESYNC_EPOCH_MISMATCH,
            Self::SequenceGap => RESYNC_SEQUENCE_GAP,
        }
    }
}

/// Result of applying one decoded state frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplicaApplyOutcome {
    Applied,
    Duplicate,
    Stale,
    NeedResync(ReplicaResyncReason),
}

/// Network/presentation statistics surfaced in the validation report.
#[derive(Debug, Clone, Default)]
pub(crate) struct ReplicaStats {
    pub baselines_applied: u64,
    pub deltas_applied: u64,
    pub duplicate_deltas: u64,
    pub stale_deltas: u64,
    pub update_sequence_gaps: u64,
    pub resync_requests: u64,
    pub events_applied: u64,
    pub duplicate_events: u64,
    pub object_entries: u64,
    pub state_bytes: u64,
    pub delta_packets: u64,
    pub coherent_delta_packets: u64,
    pub coherent_delta_bytes: u64,
    pub ordnance_priority_deltas: u64,
    pub ordnance_priority_delta_bytes: u64,
    pub lane_priority_deltas: u64,
    pub lane_priority_delta_bytes: u64,
    pub continuation_delta_packets: u64,
    pub continuation_delta_bytes: u64,
    pub largest_delta_payload: usize,
    pub newest_server_tick: u64,
    /// Per-entity presented quanta spent interpolating between authoritative
    /// samples, extrapolating beyond the newest sample, or holding at a
    /// clamped endpoint. The balance is the remote-motion continuity metric.
    pub remote_interp_quanta: u64,
    pub remote_extrap_quanta: u64,
    pub remote_hold_quanta: u64,
}

/// Convert one wire object entry into the canonical cg-core object shape
/// used by existing presentation helpers. AI channels that have no place in
/// `Object` remain in the wire entry beside it.
pub(crate) fn object_from_wire(state: &ObjectState) -> Option<cg_core::Object> {
    let behavior = behavior_from_wire(state.behavior).ok()?;
    Some(cg_core::Object {
        generation: state.generation,
        alive: state.alive != 0,
        behavior,
        unit: (state.unit != 0).then_some(cg_mission::UnitRef(u32::from(state.unit))),
        x: i64::from(state.x),
        z: i64::from(state.z),
        alt: i64::from(state.alt),
        flags: state.flags,
        damage: state.damage,
        hull: state.hull,
        age: state.age,
        vx: i64::from(state.vx),
        vz: i64::from(state.vz),
        vy: i64::from(state.vy),
        pitch: state.pitch,
        yaw: state.yaw,
        roll: state.roll,
        rotor: i64::from(state.rotor),
        blast_radius: i64::from(state.blast_radius),
        dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
    })
}

/// One entity's authoritative samples. Entries are complete states, so the
/// newest sample alone is a valid render fallback even after packet loss.
#[derive(Debug, Clone)]
struct EntitySamples {
    samples: VecDeque<ObjectState>,
    /// Baseline occupants already exist before the first sample and remain
    /// visible while the interpolation clock is behind that sample. Entities
    /// first introduced by a delta did not exist at earlier sample times;
    /// showing them immediately would park a newborn projectile at its muzzle
    /// for the whole interpolation delay.
    visible_before_first_sample: bool,
}

impl EntitySamples {
    fn new(state: ObjectState) -> Self {
        Self::with_visibility(state, true)
    }

    fn spawned(state: ObjectState) -> Self {
        Self::with_visibility(state, false)
    }

    fn with_visibility(state: ObjectState, visible_before_first_sample: bool) -> Self {
        let mut samples = VecDeque::with_capacity(ENTITY_SAMPLE_MEMORY);
        samples.push_back(state);
        Self {
            samples,
            visible_before_first_sample,
        }
    }

    fn push(&mut self, state: ObjectState) {
        let replace = self
            .samples
            .back()
            .is_some_and(|latest| latest.server_tick >= state.server_tick);
        if replace {
            // Retransmitted static refreshes and reordered split datagrams
            // for the same tick carry complete state. Keep the newest copy
            // at that tick and discard genuinely stale copies.
            if self
                .samples
                .back()
                .is_some_and(|latest| latest.server_tick == state.server_tick)
            {
                *self.samples.back_mut().unwrap() = state;
            }
            return;
        }
        self.samples.push_back(state);
        while self.samples.len() > ENTITY_SAMPLE_MEMORY {
            self.samples.pop_front();
        }
    }

    fn newest(&self) -> Option<&ObjectState> {
        self.samples.back()
    }

    /// Sample at a server-tick clock. Position interpolation uses wrapping
    /// object-coordinate deltas; angles use wrapping full-circle deltas.
    /// Large discontinuities snap because they are teleports, retemplates,
    /// destruction morphs, or lifecycle artifacts rather than smooth motion.
    ///
    /// Ordnance is the deliberate low-latency exception. A shell/missile is
    /// short-lived, fast, and mostly ballistic, so parking it behind the
    /// 200 ms entity interpolation buffer makes the authoritative shot
    /// appear late and visibly detached from the firing aircraft. Render the
    /// newest authoritative ordnance sample immediately and extrapolate it
    /// only across the current update gap; the next complete state replaces
    /// that estimate. Non-ordnance entities keep the bracketing delay.
    fn sample_at(&self, tick: f64) -> Option<ObjectState> {
        let newest = self.newest()?.clone();
        if behavior_from_wire(newest.behavior)
            .map(|behavior| behavior.is_ordnance())
            .unwrap_or(false)
        {
            let low_latency_clock = tick + REMOTE_INTERPOLATION_DELAY_TICKS;
            let beyond = (low_latency_clock - newest.server_tick as f64).max(0.0);
            return Some(extrapolate_state(&newest, beyond.min(REMOTE_EXTRAPOLATION_CAP_TICKS)));
        }
        let first_tick = self.samples.front()?.server_tick as f64;
        if !self.visible_before_first_sample && tick < first_tick {
            return None;
        }
        if self.samples.len() < 2 {
            return Some(extrapolate_state(&newest, (tick - newest.server_tick as f64).min(REMOTE_EXTRAPOLATION_CAP_TICKS)));
        }
        if tick <= self.samples.front()?.server_tick as f64 {
            return Some(self.samples.front()?.clone());
        }
        if tick >= newest.server_tick as f64 {
            let beyond = tick - newest.server_tick as f64;
            return Some(extrapolate_state(&newest, beyond.min(REMOTE_EXTRAPOLATION_CAP_TICKS)));
        }
        let mut older = None;
        let mut newer = None;
        for sample in &self.samples {
            if (sample.server_tick as f64) <= tick {
                older = Some(sample);
            } else {
                newer = Some(sample);
                break;
            }
        }
        let (Some(older), Some(newer)) = (older, newer) else {
            return Some(newest);
        };
        let span = (newer.server_tick - older.server_tick) as f64;
        if span <= 0.0 {
            return Some(newer.clone());
        }
        let alpha = ((tick - older.server_tick as f64) / span).clamp(0.0, 1.0);
        Some(interpolate_state(older, newer, alpha))
    }

    /// Whether this entity can visibly move: it either carries velocity in
    /// its newest sample or has been observed changing across updates.
    /// Static single-sample entities are excluded from continuity metrics
    /// because every presentation mode renders them identically.
    fn is_dynamic(&self) -> bool {
        if self.samples.len() >= 2 {
            return true;
        }
        self.newest()
            .is_some_and(|newest| newest.vx != 0 || newest.vz != 0 || newest.vy != 0)
    }

    /// Classification of the presentation clock's position relative to this
    /// entity's authoritative sample history. Aggregated into replica stats
    /// so remote-motion continuity is measured rather than assumed.
    fn sample_mode(&self, clock: f64) -> RemoteSampleMode {
        let Some(newest) = self.newest() else {
            return RemoteSampleMode::Hold;
        };
        let oldest_tick = self.samples.front().map(|oldest| oldest.server_tick as f64).unwrap_or(0.0);
        if self.samples.len() < 2 || clock >= newest.server_tick as f64 {
            if clock > newest.server_tick as f64 {
                RemoteSampleMode::Extrapolate
            } else {
                RemoteSampleMode::Hold
            }
        } else if clock <= oldest_tick {
            RemoteSampleMode::Hold
        } else {
            RemoteSampleMode::Interpolate
        }
    }
}

/// Where the presentation clock sits relative to an entity's sample history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteSampleMode {
    Interpolate,
    Extrapolate,
    Hold,
}

fn wrapping_delta_i32(newer: i32, older: i32) -> i32 {
    newer.wrapping_sub(older)
}

fn interpolate_wrapped_position(older: i32, newer: i32, alpha: f64) -> i32 {
    older.wrapping_add((wrapping_delta_i32(newer, older) as f64 * alpha) as i32)
}

fn interpolate_angle(older: u32, newer: u32, alpha: f64) -> u32 {
    let delta = newer.wrapping_sub(older) as i32;
    older.wrapping_add((delta as f64 * alpha) as i32 as u32)
}

fn interpolate_velocity(older: i32, newer: i32, alpha: f64) -> i32 {
    older.wrapping_add((newer.wrapping_sub(older) as f64 * alpha) as i32)
}

fn interpolate_state(
    older: &ObjectState,
    newer: &ObjectState,
    alpha: f64,
) -> ObjectState {
    let mut out = newer.clone();
    let discontinuity = wrapping_delta_i32(newer.x, older.x).abs()
        .max(wrapping_delta_i32(newer.z, older.z).abs())
        .max(wrapping_delta_i32(newer.alt, older.alt).abs())
        >= 96 << 19;
    if discontinuity || newer.generation != older.generation || newer.type_index != older.type_index {
        return out;
    }
    out.x = interpolate_wrapped_position(older.x, newer.x, alpha);
    out.z = interpolate_wrapped_position(older.z, newer.z, alpha);
    out.alt = interpolate_wrapped_position(older.alt, newer.alt, alpha);
    out.vx = interpolate_velocity(older.vx, newer.vx, alpha);
    out.vz = interpolate_velocity(older.vz, newer.vz, alpha);
    out.vy = interpolate_velocity(older.vy, newer.vy, alpha);
    out.pitch = interpolate_angle(older.pitch, newer.pitch, alpha);
    out.yaw = interpolate_angle(older.yaw, newer.yaw, alpha);
    out.roll = interpolate_angle(older.roll, newer.roll, alpha);
    out.rotor = interpolate_velocity(older.rotor, newer.rotor, alpha);
    // Ground-vehicle articulation lanes are continuous servo channels on
    // the same 10 Hz sample stream: steering plus desired/actual turret
    // angles. Stepping them at snapshot rate reads as a violent hitch in
    // any view tied to the barrel (the ground chase boom follows the gun),
    // so they interpolate exactly like the hull attitude lanes. The wire
    // lanes are behavior-polymorphic - for aircraft these slots carry
    // packed bytes and for missiles guidance state - so only the Vehicle
    // family is eligible, and the byte-wide route/control lanes 0..1 stay
    // stepped. Lane 7 is unused for ground vehicles.
    if newer.behavior == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Vehicle) {
        for lane in 2..=4 {
            out.visual_ai[lane] = interpolate_angle(
                older.visual_ai[lane] as u32,
                newer.visual_ai[lane] as u32,
                alpha,
            ) as i32;
        }
        for lane in 5..=6 {
            out.visual_ai[lane] =
                interpolate_velocity(older.visual_ai[lane], newer.visual_ai[lane], alpha);
        }
    }
    out
}

fn extrapolate_state(state: &ObjectState, ticks: f64) -> ObjectState {
    let mut out = state.clone();
    if ticks <= 0.0 {
        return out;
    }
    out.x = out.x.wrapping_add((f64::from(out.vx) * ticks) as i32);
    out.z = out.z.wrapping_add((f64::from(out.vz) * ticks) as i32);
    out.alt = out.alt.wrapping_add((f64::from(out.vy) * ticks) as i32);
    out
}

/// Authoritative replica state. Object entries are keyed by fixed slot;
/// the generation inside every entry is the entity generation. A changed
/// generation replaces the entity rather than inheriting interpolation
/// history.
pub(crate) struct Replica {
    epoch: u32,
    baseline_ready: bool,
    baseline_id: u32,
    baseline_tick: u64,
    highest_update_seq: u64,
    update_frontier_initialized: bool,
    seen_update_seqs: VecDeque<u64>,
    seen_update_seq_set: std::collections::HashSet<u64>,
    pending_missing_updates: BTreeMap<u64, u64>,
    reorder_clock: u64,
    newest_server_tick: u64,
    newest_lane_mission_tick: u64,
    ticks_since_update: u64,
    quanta_since_fresh_tick: u64,
    pub(crate) wind: cg_mission::WindState,
    objects: BTreeMap<u16, EntitySamples>,
    pub(crate) lanes: BTreeMap<u8, LaneState>,
    pub(crate) objective_lanes: [i32; 64],
    pub(crate) mission: cg_netproto::MissionTrailer,
    seen_events: VecDeque<u64>,
    seen_event_set: std::collections::HashSet<u64>,
    pending_events: Vec<WorldEvent>,
    resync_needed: Option<ReplicaResyncReason>,
    pub(crate) stats: ReplicaStats,
    interpolation_clock: Option<f64>,
    /// Desired remote sample time (normally newest server tick minus the
    /// interpolation delay). The clock approaches this target by bounded
    /// slew rather than discontinuous re-anchoring.
    interpolation_clock_target: Option<f64>,
}

impl Replica {
    pub(crate) fn new(epoch: u32) -> Self {
        Replica {
            epoch,
            baseline_ready: false,
            baseline_id: 0,
            baseline_tick: 0,
            highest_update_seq: 0,
            update_frontier_initialized: false,
            seen_update_seqs: VecDeque::new(),
            seen_update_seq_set: std::collections::HashSet::new(),
            pending_missing_updates: BTreeMap::new(),
            reorder_clock: 0,
            newest_server_tick: 0,
            newest_lane_mission_tick: 0,
            ticks_since_update: 0,
            quanta_since_fresh_tick: 0,
            wind: cg_mission::WindState::default(),
            objects: BTreeMap::new(),
            lanes: BTreeMap::new(),
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
            seen_events: VecDeque::new(),
            seen_event_set: std::collections::HashSet::new(),
            pending_events: Vec::new(),
            resync_needed: Some(ReplicaResyncReason::MissingBaseline),
            stats: ReplicaStats::default(),
            interpolation_clock: None,
            interpolation_clock_target: None,
        }
    }

    pub(crate) fn baseline_ready(&self) -> bool {
        self.baseline_ready
    }

    pub(crate) fn baseline_id(&self) -> u32 {
        self.baseline_id
    }

    pub(crate) fn highest_update_seq(&self) -> u64 {
        self.highest_update_seq
    }

    pub(crate) fn newest_server_tick(&self) -> u64 {
        self.newest_server_tick
    }

    /// Presented quanta since the replica last observed a newer authoritative
    /// server tick. Reordered old datagrams prove transport liveness but do
    /// not reset this freshness measure.
    pub(crate) fn quanta_since_fresh_tick(&self) -> u64 {
        self.quanta_since_fresh_tick
    }

    pub(crate) fn object_count(&self) -> usize {
        self.objects.len()
    }

    pub(crate) fn object_state(&self, index: u16) -> Option<&ObjectState> {
        self.objects.get(&index).and_then(EntitySamples::newest)
    }

    pub(crate) fn object_states(&self) -> impl Iterator<Item = &ObjectState> {
        self.objects.values().filter_map(EntitySamples::newest)
    }

    pub(crate) fn resync_needed(&self) -> Option<ReplicaResyncReason> {
        self.resync_needed
    }

    pub(crate) fn note_resync_requested(&mut self) {
        self.stats.resync_requests += 1;
        self.resync_needed = None;
    }

    /// Apply one complete canonical baseline. A newer baseline for the same
    /// epoch is a full replica reset: stale generations and slots must not
    /// survive merely because their slots are absent from the baseline.
    /// A baseline whose server tick is older than already-applied UDP state
    /// is a delayed TCP artifact, not authoritative regression: applying it
    /// would rewind the replica and snap every entity backwards, so it is
    /// rejected as stale instead.
    pub(crate) fn apply_baseline(&mut self, baseline: WorldBaseline) -> ReplicaApplyOutcome {
        if baseline.epoch != self.epoch {
            self.resync_needed = Some(ReplicaResyncReason::EpochMismatch);
            return ReplicaApplyOutcome::NeedResync(ReplicaResyncReason::EpochMismatch);
        }
        if self.baseline_ready && baseline.baseline_id < self.baseline_id {
            return ReplicaApplyOutcome::Stale;
        }
        if self.baseline_ready && baseline.server_tick < self.newest_server_tick {
            self.stats.stale_deltas += 1;
            return ReplicaApplyOutcome::Stale;
        }
        self.baseline_ready = true;
        self.baseline_id = baseline.baseline_id;
        self.baseline_tick = baseline.server_tick;
        self.newest_server_tick = self.newest_server_tick.max(baseline.server_tick);
        self.ticks_since_update = 0;
        self.quanta_since_fresh_tick = 0;
        self.wind = cg_mission::WindState {
            vector_x: baseline.wind.vector_x,
            vector_z: baseline.wind.vector_z,
            direction: baseline.wind.direction,
            strength: baseline.wind.strength,
            jitter: baseline.wind.jitter,
            rng: baseline.wind.rng,
        };
        self.objects.clear();
        for object in baseline.objects {
            self.stats.object_entries += 1;
            self.objects.insert(object.index, EntitySamples::new(object));
        }
        self.lanes.clear();
        for lane in baseline.lanes {
            self.lanes.insert(lane.lane, lane);
        }
        self.objective_lanes = baseline.objective_lanes;
        self.mission = baseline.mission;
        // Update sequence numbers are one epoch-wide stream; they do not
        // restart at a recovery baseline. The first post-baseline datagram
        // therefore reinitializes the contiguous frontier wherever the
        // stream currently is, while exact pre-baseline duplicates remain
        // recognizable through the bounded seen-sequence cache.
        self.update_frontier_initialized = false;
        self.pending_missing_updates.clear();
        self.reorder_clock = 0;
        self.newest_lane_mission_tick = baseline.server_tick;
        // A routine refresh baseline must not rewind the presentation clock:
        // in steady state it already tracks newest_tick minus the interpolation
        // delay, so resetting it here would visibly replay several seconds of
        // remote motion on every keyframe. Recovery baselines after loss pull
        // the clock forward out of the extrapolation cap instead.
        let baseline_clock = baseline.server_tick as f64 - REMOTE_INTERPOLATION_DELAY_TICKS;
        self.interpolation_clock = Some(match self.interpolation_clock {
            None => baseline_clock,
            Some(clock) => clock.max(baseline_clock),
        });
        self.interpolation_clock_target = Some(baseline_clock);
        self.resync_needed = None;
        self.stats.baselines_applied += 1;
        ReplicaApplyOutcome::Applied
    }

    /// Apply one bounded world-update datagram. Entries are complete states,
    /// so packet reordering never corrupts the replica. A dropped continuation
    /// only delays the entries it carried; heartbeat mission/trailer data in
    /// every datagram still advances.
    pub(crate) fn apply_delta(&mut self, delta: WorldDelta, payload_len: usize) -> ReplicaApplyOutcome {
        if delta.epoch != self.epoch {
            self.resync_needed = Some(ReplicaResyncReason::EpochMismatch);
            return ReplicaApplyOutcome::NeedResync(ReplicaResyncReason::EpochMismatch);
        }
        if !self.baseline_ready || delta.baseline_id > self.baseline_id {
            self.resync_needed = Some(ReplicaResyncReason::MissingBaseline);
            return ReplicaApplyOutcome::NeedResync(ReplicaResyncReason::MissingBaseline);
        }
        if delta.baseline_id < self.baseline_id {
            self.stats.stale_deltas += 1;
            return ReplicaApplyOutcome::Stale;
        }
        let ordnance_priority = delta.flags & cg_netproto::WORLD_DELTA_FLAG_ORDNANCE_PRIORITY != 0;
        let lane_priority = delta.flags & cg_netproto::WORLD_DELTA_FLAG_LANE_PRIORITY != 0;
        self.stats.delta_packets += 1;
        self.stats.state_bytes += payload_len as u64;
        if ordnance_priority {
            self.stats.ordnance_priority_deltas += 1;
            self.stats.ordnance_priority_delta_bytes += payload_len as u64;
        } else if lane_priority {
            self.stats.lane_priority_deltas += 1;
            self.stats.lane_priority_delta_bytes += payload_len as u64;
        } else {
            self.stats.coherent_delta_packets += 1;
            self.stats.coherent_delta_bytes += payload_len as u64;
        }
        if delta.flags & cg_netproto::WORLD_DELTA_FLAG_CONTINUATION != 0 {
            self.stats.continuation_delta_packets += 1;
            self.stats.continuation_delta_bytes += payload_len as u64;
        }
        self.stats.largest_delta_payload = self.stats.largest_delta_payload.max(payload_len);
        // A recovery/keyframe baseline is a complete atomic reset. Packets
        // emitted before that tick may still arrive afterwards on UDP; their
        // events and object generations are pre-reset information and must
        // not resurrect presentation artifacts into the newer replica.
        if delta.server_tick < self.baseline_tick {
            self.stats.stale_deltas += 1;
            return ReplicaApplyOutcome::Stale;
        }
        if self.seen_update_seq_set.contains(&delta.update_seq) {
            self.stats.duplicate_deltas += 1;
            return ReplicaApplyOutcome::Duplicate;
        }

        // Accept reordered packets instead of treating every lower sequence
        // as a duplicate. Object samples are generation/tick checked, lane
        // and mission state have their own server-tick regression guard, and
        // events use stable ids. Missing sequences are tracked only for
        // diagnostics, never escalated into a baseline resync: every entry is
        // a complete state, so a lost fragment costs at most one update of
        // interpolation error for the entries it carried, moving objects are
        // re-emitted at the next update tick, and the server's periodic
        // refresh keyframe repairs the rare last-update-of-a-static-object
        // case on a bounded cadence. Escalating individual gaps instead
        // produces a resync storm under steady loss: at a few percent
        // datagram loss every fragmented batch leaves a missing sequence,
        // each expiry requests a multi-megabyte TCP baseline, and the
        // recovery traffic itself congests the impaired link further.
        if !self.update_frontier_initialized {
            self.update_frontier_initialized = true;
            self.highest_update_seq = delta.update_seq;
        } else if delta.update_seq > self.highest_update_seq {
            let gap_len = delta.update_seq - self.highest_update_seq - 1;
            if gap_len != 0 {
                self.stats.update_sequence_gaps = self.stats.update_sequence_gaps.saturating_add(gap_len);
                if gap_len <= PENDING_MISSING_UPDATE_CAP as u64
                    && self.pending_missing_updates.len() + gap_len as usize <= PENDING_MISSING_UPDATE_CAP
                {
                    let deadline = self.reorder_clock + UPDATE_REORDER_WINDOW_QUANTA;
                    for missing in (self.highest_update_seq + 1)..delta.update_seq {
                        self.pending_missing_updates.insert(missing, deadline);
                    }
                }
            }
            self.highest_update_seq = delta.update_seq;
        } else {
            self.pending_missing_updates.remove(&delta.update_seq);
        }
        self.seen_update_seq_set.insert(delta.update_seq);
        self.seen_update_seqs.push_back(delta.update_seq);
        while self.seen_update_seqs.len() > UPDATE_SEQUENCE_MEMORY {
            if let Some(seq) = self.seen_update_seqs.pop_front() {
                self.seen_update_seq_set.remove(&seq);
            }
        }

        if !ordnance_priority && !lane_priority {
            if delta.server_tick > self.newest_server_tick {
                self.newest_server_tick = delta.server_tick;
                self.quanta_since_fresh_tick = 0;
                // The presentation clock advances once per presented quantum, but
                // nothing guarantees the client's frame rate equals the server
                // tick rate: a slow renderer drifts behind the sample window and
                // a fast one outruns the newest sample into extrapolation. Record
                // the desired clock here; `advance_interpolation_clock` slews to
                // it. A direct assignment would be a sample-time discontinuity
                // and therefore a visible simultaneous jump in every moving
                // remote object, especially after a delayed frame or packet loss.
                self.interpolation_clock_target =
                    Some(delta.server_tick as f64 - REMOTE_INTERPOLATION_DELAY_TICKS);
            }
            self.ticks_since_update = 0;
        }
        if !ordnance_priority && delta.server_tick >= self.newest_lane_mission_tick {
            // Lane-priority fragments are allowed to advance lane/mission
            // state because those states are exactly the fresh fire-control
            // data they carry. They still stay out of the heartbeat-only
            // object interpolation-clock path above. Ordnance fragments are
            // object/event-only and never consume this branch.
            self.newest_lane_mission_tick = self.newest_lane_mission_tick.max(delta.server_tick);
            self.mission = delta.mission;
            for lane in delta.lanes {
                self.lanes.insert(lane.lane, lane);
            }
        }
        for object in delta.objects {
            self.stats.object_entries += 1;
            match self.objects.get_mut(&object.index) {
                Some(samples) => {
                    let newest_generation = samples.newest().map(|latest| latest.generation).unwrap_or(0);
                    if newest_generation == object.generation {
                        samples.push(object);
                    } else if object.generation > newest_generation {
                        self.objects.insert(object.index, EntitySamples::spawned(object));
                    } else {
                        self.stats.stale_deltas += 1;
                    }
                }
                None => {
                    self.objects.insert(object.index, EntitySamples::spawned(object));
                }
            }
        }
        for event in delta.events {
            if self.seen_event_set.insert(event.event_id) {
                self.seen_events.push_back(event.event_id);
                self.pending_events.push(event);
                self.stats.events_applied += 1;
            } else {
                self.stats.duplicate_events += 1;
            }
        }
        while self.seen_events.len() > EVENT_MEMORY {
            if let Some(id) = self.seen_events.pop_front() {
                self.seen_event_set.remove(&id);
            }
        }
        self.stats.deltas_applied += 1;
        ReplicaApplyOutcome::Applied
    }

    /// Lifecycle retirement is authoritative even if the slot disappears
    /// entirely. Retained event repetitions make this idempotent.
    fn apply_lifecycle_event(&mut self, event: &WorldEvent) {
        if event.kind != event_kind::LIFECYCLE_RETIRED || event.object.valid == 0 {
            return;
        }
        if self
            .objects
            .get(&event.object.index)
            .and_then(EntitySamples::newest)
            .is_some_and(|latest| latest.generation == event.object.generation)
        {
            self.objects.remove(&event.object.index);
        }
    }

    /// Drain stable-ID events exactly once into presentation. Lifecycle
    /// retirement side effects are applied here, after deduplication.
    pub(crate) fn drain_events(&mut self) -> Vec<WorldEvent> {
        let events = std::mem::take(&mut self.pending_events);
        for event in &events {
            self.apply_lifecycle_event(event);
        }
        events
    }

    /// Advance the local presentation clock by one displayed 60 Hz quantum.
    /// The clock follows server ticks but never waits for every intermediate
    /// tick. It is clamped to the newest authoritative tick minus the bounded
    /// interpolation delay; during loss it may extrapolate up to the cap.
    pub(crate) fn advance_interpolation_clock(&mut self) {
        self.ticks_since_update = self.ticks_since_update.saturating_add(1);
        self.quanta_since_fresh_tick = self.quanta_since_fresh_tick.saturating_add(1);
        self.reorder_clock = self.reorder_clock.saturating_add(1);
        while self
            .pending_missing_updates
            .first_key_value()
            .is_some_and(|(_, deadline)| *deadline <= self.reorder_clock)
        {
            // Expiry only retires the diagnostic bookkeeping. The missing
            // datagram is genuinely gone, but per the apply-path contract
            // that loss is benign: complete-state entries, re-emitted movers,
            // and the periodic refresh keyframe bound the damage without a
            // recovery storm.
            let seq = *self.pending_missing_updates.first_key_value().map(|(seq, _)| seq).unwrap();
            self.pending_missing_updates.remove(&seq);
        }
        let Some(clock) = self.interpolation_clock.as_mut() else {
            return;
        };
        // The presentation clock always advances. While updates are healthy
        // it naturally tracks newest_tick minus the interpolation delay;
        // when updates stop it keeps moving so a lost packet never freezes
        // either input response or the displayed world. Sampling itself
        // caps velocity-only extrapolation.
        *clock += 1.0;
        if let Some(target) = self.interpolation_clock_target.as_mut() {
            // The authoritative target is a moving stream position, not a
            // fixed attractor. It must advance by the same elapsed quantum as
            // the presentation clock; otherwise a synchronized clock would
            // be dragged backward at 0.875x between updates and then race
            // forward after each refresh, producing a visible velocity
            // sawtooth in every remote object. Fast movers expose that
            // artifact most clearly as ordnance stutter.
            *target += 1.0;
            let error = *target - *clock;
            if error.abs() <= REMOTE_CLOCK_MAX_SLEW_TICKS_PER_QUANTUM {
                *clock = *target;
            } else {
                *clock += error.signum() * REMOTE_CLOCK_MAX_SLEW_TICKS_PER_QUANTUM;
            }
        }
        let clock_value = *clock;
        for samples in self.objects.values() {
            // Continuity evidence is meaningful only for entities that can
            // visibly move. A static building or tree appears in the baseline
            // once and is never re-emitted because delta suppression correctly
            // drops unchanged entries; its thin sample history then parks the
            // clock past the newest sample forever, which is visually identical
            // to interpolation for a zero-velocity object and must not count
            // as extrapolation.
            if !samples.is_dynamic() {
                continue;
            }
            match samples.sample_mode(clock_value) {
                RemoteSampleMode::Interpolate => self.stats.remote_interp_quanta += 1,
                RemoteSampleMode::Extrapolate => self.stats.remote_extrap_quanta += 1,
                RemoteSampleMode::Hold => self.stats.remote_hold_quanta += 1,
            }
        }
        if self.ticks_since_update >= RECOVERY_UPDATE_GAP_TICKS && self.resync_needed.is_none() {
            self.resync_needed = Some(ReplicaResyncReason::SequenceGap);
        }
    }

    /// Current server-tick estimate represented by the smoothly advancing
    /// presentation clock. Remote object samples are intentionally delayed by
    /// `REMOTE_INTERPOLATION_DELAY_TICKS`; adding that delay back yields the
    /// local presentation-time estimate without quantizing it to coherent
    /// update arrival bursts. This is presentation timing only, never an
    /// authoritative gameplay frontier.
    pub(crate) fn presentation_clock_server_tick(&self) -> Option<u64> {
        self.interpolation_clock
            .map(|clock| (clock + REMOTE_INTERPOLATION_DELAY_TICKS).floor().max(0.0) as u64)
    }

    /// Interpolated remote-object states for the current presentation clock.
    /// `exclude_index` is normally the local ownship object slot; ownship is
    /// supplied by prediction/reconciliation instead of remote interpolation.
    pub(crate) fn interpolated_objects(&self, exclude_index: Option<u16>) -> Vec<ObjectState> {
        let Some(clock) = self.interpolation_clock else {
            return Vec::new();
        };
        self.objects
            .iter()
            .filter(|(index, _)| Some(**index) != exclude_index)
            .filter_map(|(_, samples)| samples.sample_at(clock))
            .collect()
    }

    /// Latest authoritative lane for the local player.
    pub(crate) fn lane(&self, lane: u8) -> Option<&LaneState> {
        self.lanes.get(&lane)
    }

    /// Object sample at exactly `server_tick`, if that tick's entry arrived.
    /// Ownship rebasing requires this exact-tick pair: the lane's dynamics
    /// and input frontiers describe one authoritative tick, so the pose must
    /// come from the same tick rather than from the newest independent
    /// object datagram.
    pub(crate) fn object_state_at_tick(&self, index: u16, server_tick: u64) -> Option<&ObjectState> {
        self.objects
            .get(&index)
            .and_then(|samples| samples.samples.iter().find(|sample| sample.server_tick == server_tick))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_netproto::{ObjectRef, TargetMemorySlot, CODEC_VERSION};

    fn object(index: u16, tick: u64, x: i32) -> ObjectState {
        ObjectState {
            server_tick: tick,
            index,
            generation: 1,
            behavior: 2,
            alive: 1,
            lifecycle: 1,
            unit: 0,
            type_index: 3,
            flags: 1,
            hull: 10,
            damage: 0,
            age: tick as i64,
            x,
            z: 0,
            alt: 0,
            vx: 0x1000,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            collision_extents: [0; 4],
            visual_ai: [0; 8],
            visual_target: ObjectRef::invalid(),
            effect_ordnance: 0,
            paint: 0,
            ordnance_owner_slot: -1,
            route: 0,
            control_state: 0,
            sound_number: 0,
            sound_range_class: 0,
            sound_base_pitch: 0,
        }
    }

    fn lane(tick: u64, fire_quanta: u32) -> LaneState {
        LaneState {
            server_tick: tick,
            lane: 0,
            object: ObjectRef::invalid(),
            weapons: [0; 8],
            weapon_capacity: [0; 8],
            selected_weapon: 0,
            current_target: ObjectRef::invalid(),
            previous_target: ObjectRef::invalid(),
            target_memory: [TargetMemorySlot::default(); 6],
            target_memory_valid_count: 0,
            target_memory_active: 0,
            target_memory_countdown: 0,
            tracking_x: 0,
            tracking_z: 0,
            tracking_alt: 0,
            tracking_valid: 0,
            targeting_mode_bits: 0,
            queued_target_scans: 0,
            queued_waypoint_cycles: 0,
            active_waypoint: 0,
            fire_quanta,
            cannon_signature_timer: 0,
            signature_suppression_countdown: 0,
            signature_suppression_pending: 0,
            efams: 0,
            stores_rail: 0,
            rail_animating: 0,
            rail_reversing: 0,
            pending_hardpoint: 255,
            hardpoint_counter: 0,
            landing_cue_valid: 0,
            landing_cue_horizontal_distance: 0,
            landing_cue_effective_radius: 0,
            dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default().into(),
            continuous_input_seq_applied: 0,
            edge_input_seq_applied: 0,
            kill_stats: [0; 7],
        }
    }

    fn delta(seq: u64, tick: u64, objects: Vec<ObjectState>) -> WorldDelta {
        WorldDelta {
            codec_version: CODEC_VERSION,
            epoch: 7,
            update_seq: seq,
            server_tick: tick,
            baseline_id: 1,
            flags: 0,
            objects,
            lanes: Vec::new(),
            events: Vec::new(),
            mission: cg_netproto::MissionTrailer::default(),
        }
    }

    fn baseline(objects: Vec<ObjectState>) -> WorldBaseline {
        WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 7,
            baseline_id: 1,
            server_tick: 10,
            wind: cg_netproto::Wind::default(),
            objects,
            lanes: Vec::new(),
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
        }
    }

    #[test]
    fn vehicle_articulation_lanes_interpolate_with_the_transform() {
        let mut older = object(3, 10, 0);
        older.visual_ai[0] = 5;
        older.visual_ai[2] = 0x1000_0000u32 as i32;
        older.visual_ai[3] = 0x2000_0000u32 as i32;
        older.visual_ai[4] = 0x3000_0000u32 as i32;
        older.visual_ai[5] = 100;
        older.visual_ai[6] = 200;
        let mut newer = object(3, 16, 0);
        newer.visual_ai[0] = 9;
        newer.visual_ai[2] = 0x2000_0000u32 as i32;
        newer.visual_ai[3] = 0x4000_0000u32 as i32;
        newer.visual_ai[4] = 0x5000_0000u32 as i32;
        newer.visual_ai[5] = 300;
        newer.visual_ai[6] = 600;

        let mid = interpolate_state(&older, &newer, 0.5);
        assert_eq!(mid.visual_ai[2], 0x1800_0000u32 as i32, "steering angle interpolates");
        assert_eq!(mid.visual_ai[3], 0x3000_0000u32 as i32, "desired turret yaw interpolates");
        assert_eq!(mid.visual_ai[4], 0x4000_0000u32 as i32, "actual turret yaw interpolates");
        assert_eq!(mid.visual_ai[5], 200, "turret pitch lanes interpolate linearly");
        assert_eq!(mid.visual_ai[6], 400);
        assert_eq!(mid.visual_ai[0], 9, "route/control bytes are not continuous channels");
        assert_eq!(mid.visual_ai[7], 0, "the unused lane is never touched");

        // Behavior-polymorphic lanes: non-vehicle objects keep the newest
        // sample byte-for-byte because the same slots mean packed control
        // bytes or guidance state rather than angles.
        let mut projectile_old = object(4, 10, 0);
        projectile_old.behavior = 6;
        projectile_old.visual_ai[4] = 111;
        let mut projectile_new = object(4, 16, 0);
        projectile_new.behavior = 6;
        projectile_new.visual_ai[4] = 999;
        let projectile_mid = interpolate_state(&projectile_old, &projectile_new, 0.5);
        assert_eq!(projectile_mid.visual_ai[4], 999);
    }

    #[test]
    fn delta_loss_does_not_remove_or_freeze_complete_entity_state() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 7,
            baseline_id: 1,
            server_tick: 10,
            wind: cg_netproto::Wind::default(),
            objects: vec![object(3, 10, 0)],
            lanes: Vec::new(),
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
        });
        assert_eq!(replica.apply_delta(delta(1, 11, vec![object(3, 11, 0x1000)]), 100), ReplicaApplyOutcome::Applied);
        // Sequence 2 is lost. Sequence 3 is still accepted because entries
        // are complete states rather than patches against sequence 2.
        assert_eq!(replica.apply_delta(delta(3, 13, vec![object(3, 13, 0x3000)]), 100), ReplicaApplyOutcome::Applied);
        assert_eq!(replica.stats.update_sequence_gaps, 1);
        assert_eq!(replica.object_state(3).unwrap().x, 0x3000);
    }

    #[test]
    fn reordered_lower_sequence_is_accepted_without_regressing_state() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(vec![object(3, 10, 0)]));
        assert_eq!(replica.apply_delta(delta(1, 11, vec![object(3, 11, 0x1000)]), 100), ReplicaApplyOutcome::Applied);
        let mut newer = delta(3, 13, vec![object(3, 13, 0x3000)]);
        newer.mission.objectives_remaining = 5;
        assert_eq!(replica.apply_delta(newer, 100), ReplicaApplyOutcome::Applied);
        assert!(replica.resync_needed().is_none());

        let mut late = delta(2, 12, vec![object(3, 12, 0x2000)]);
        late.mission.objectives_remaining = 7;
        assert_eq!(replica.apply_delta(late, 100), ReplicaApplyOutcome::Applied);
        assert_eq!(replica.object_state(3).unwrap().x, 0x3000);
        assert_eq!(replica.mission.objectives_remaining, 5);
        assert!(replica.pending_missing_updates.is_empty(), "the late packet filled the reorder gap");
        for _ in 0..UPDATE_REORDER_WINDOW_QUANTA - 1 {
            replica.advance_interpolation_clock();
        }
        assert!(replica.resync_needed().is_none());
    }

    /// A newly allocated non-ordnance remote entity has no authoritative
    /// existence before its first sample. It must enter the interpolated
    /// world when the presentation clock reaches that birth tick rather than
    /// appearing early and freezing at the spawn pose for the whole
    /// interpolation delay. Baseline occupants are different: they already
    /// existed before the snapshot and remain visible while the clock is
    /// behind it.
    #[test]
    fn delta_spawn_waits_for_presentation_clock_to_reach_birth_tick() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(Vec::new()));
        assert_eq!(replica.apply_delta(delta(1, 16, vec![object(3, 16, 0x1000)]), 100), ReplicaApplyOutcome::Applied);
        replica.interpolation_clock = Some(15.999);
        assert!(replica.interpolated_objects(None).is_empty());
        replica.interpolation_clock = Some(16.0);
        let objects = replica.interpolated_objects(None);
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0].x, 0x1000);

        let mut baseline_replica = Replica::new(7);
        baseline_replica.apply_baseline(baseline(vec![object(4, 10, 0x2000)]));
        assert_eq!(baseline_replica.interpolation_clock, Some(-2.0));
        assert_eq!(baseline_replica.interpolated_objects(None).len(), 1);
    }

    /// Ordnance does not pay the entity-buffer delay. At the steady-state
    /// clock position `newest_update - 12`, the first sample is already
    /// visible at its authoritative pose; six quanta later it has advanced
    /// by velocity across the not-yet-arrived update gap instead of freezing.
    #[test]
    fn ordnance_spawn_uses_low_latency_velocity_extrapolation() {
        let mut shot = object(9, 16, 0x1000);
        shot.behavior = 6;
        let samples = EntitySamples::spawned(shot.clone());
        let at_update_arrival = samples.sample_at(4.0).expect("ordnance is visible immediately");
        assert_eq!(at_update_arrival.x, 0x1000);
        let across_update_gap = samples.sample_at(10.0).expect("ordnance extrapolates across the update gap");
        assert_eq!(across_update_gap.x, 0x1000 + 6 * 0x1000);

        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(Vec::new()));
        assert_eq!(replica.apply_delta(delta(1, 16, vec![shot]), 100), ReplicaApplyOutcome::Applied);
        replica.interpolation_clock = Some(4.0);
        let objects = replica.interpolated_objects(None);
        assert_eq!(objects.len(), 1, "newborn ordnance must not wait twelve ticks to appear");
        assert_eq!(objects[0].x, 0x1000);
    }

    /// Stream accounting preserves the coherent/priority distinction and
    /// measures payload bytes independently of whether a packet is also a
    /// bounded-datagram continuation.
    #[test]
    fn stream_accounting_separates_coherent_priority_and_continuation_bytes() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(Vec::new()));

        assert_eq!(replica.apply_delta(delta(1, 11, Vec::new()), 100), ReplicaApplyOutcome::Applied);
        let mut ordnance = delta(2, 12, Vec::new());
        ordnance.flags = cg_netproto::WORLD_DELTA_FLAG_ORDNANCE_PRIORITY
            | cg_netproto::WORLD_DELTA_FLAG_CONTINUATION;
        assert_eq!(replica.apply_delta(ordnance, 110), ReplicaApplyOutcome::Applied);
        let mut lane = delta(3, 13, Vec::new());
        lane.flags = cg_netproto::WORLD_DELTA_FLAG_LANE_PRIORITY;
        assert_eq!(replica.apply_delta(lane, 120), ReplicaApplyOutcome::Applied);

        assert_eq!(replica.stats.delta_packets, 3);
        assert_eq!(replica.stats.coherent_delta_packets, 1);
        assert_eq!(replica.stats.coherent_delta_bytes, 100);
        assert_eq!(replica.stats.ordnance_priority_deltas, 1);
        assert_eq!(replica.stats.ordnance_priority_delta_bytes, 110);
        assert_eq!(replica.stats.lane_priority_deltas, 1);
        assert_eq!(replica.stats.lane_priority_delta_bytes, 120);
        assert_eq!(replica.stats.continuation_delta_packets, 1);
        assert_eq!(replica.stats.continuation_delta_bytes, 110);
    }

    /// Supplementary ordnance-spawn fragments carry newborn shots early, but
    /// they are not coherent world snapshots. They must neither advance the
    /// remote stream tick nor re-anchor the interpolation clock; doing so would
    /// push every non-ordnance mover beyond its six-tick coherent samples.
    #[test]
    fn ordnance_priority_delta_does_not_reanchor_remote_interpolation_clock() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(Vec::new()));
        assert_eq!(
            replica.apply_delta(delta(1, 16, Vec::new()), 100),
            ReplicaApplyOutcome::Applied
        );
        assert_eq!(replica.newest_server_tick(), 16);
        assert_eq!(replica.interpolation_clock_target, Some(4.0));

        let mut shot = object(9, 17, 0x1000);
        shot.behavior = 6;
        let mut priority = delta(2, 17, vec![shot]);
        priority.flags = cg_netproto::WORLD_DELTA_FLAG_ORDNANCE_PRIORITY;
        priority.mission.objectives_remaining = 9;
        assert_eq!(
            replica.apply_delta(priority, 100),
            ReplicaApplyOutcome::Applied
        );
        assert_eq!(replica.newest_server_tick(), 16);
        assert_eq!(replica.interpolation_clock_target, Some(4.0));
        assert_eq!(replica.mission.objectives_remaining, 0);
        replica.interpolation_clock = Some(5.0);
        let objects = replica.interpolated_objects(None);
        assert_eq!(objects.len(), 1, "priority ordnance is visible immediately");
        assert_eq!(objects[0].server_tick, 17);
    }

    /// Fire-control lane priority fragments are fresh lane/mission state but
    /// not object-world heartbeats. They must rebase cannon/rocket servo
    /// prediction immediately without pulling the remote interpolation clock
    /// ahead of the coherent six-tick object stream.
    #[test]
    fn lane_priority_delta_advances_lanes_without_reanchoring_remote_clock() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(Vec::new()));
        assert_eq!(
            replica.apply_delta(delta(1, 16, Vec::new()), 100),
            ReplicaApplyOutcome::Applied
        );
        assert_eq!(replica.newest_server_tick(), 16);
        assert_eq!(replica.interpolation_clock_target, Some(4.0));

        let mut priority = delta(2, 17, Vec::new());
        priority.flags = cg_netproto::WORLD_DELTA_FLAG_LANE_PRIORITY;
        let mut priority_lane = lane(17, 3);
        priority_lane.active_waypoint = 4;
        priority.lanes.push(priority_lane);
        priority.mission.objectives_remaining = 4;
        assert_eq!(
            replica.apply_delta(priority, 100),
            ReplicaApplyOutcome::Applied
        );
        assert_eq!(replica.newest_server_tick(), 16);
        assert_eq!(replica.interpolation_clock_target, Some(4.0));
        assert_eq!(replica.mission.objectives_remaining, 4);
        assert_eq!(replica.lane(0).map(|lane| lane.fire_quanta), Some(3));
        assert_eq!(replica.lane(0).map(|lane| lane.active_waypoint), Some(4));
    }

    /// Lane-priority player objects are also interpolation samples. Even when
    /// they arrive densely, the retained history must still span the remote
    /// presentation delay; otherwise their presence would evict the older
    /// heartbeat sample needed for the lower interpolation bracket and turn
    /// smooth remote motion into endpoint holding.
    #[test]
    fn dense_lane_priority_player_samples_preserve_interpolation_window() {
        let mut samples = EntitySamples::new(object(3, 0, 0));
        for tick in 1..=16 {
            samples.push(object(3, tick, tick as i32 * 0x1000));
        }
        assert_eq!(samples.sample_mode(4.0), RemoteSampleMode::Interpolate);
        let sampled = samples.sample_at(4.5).expect("dense history brackets the remote clock");
        assert_eq!(sampled.x, 0x1000 * 4 + 0x800);
    }

    /// A delayed frame must not hard re-anchor every remote object in one
    /// presentation step. The clock still advances by elapsed quanta and then
    /// slews toward its authoritative target by the bounded per-quantum rate.
    #[test]
    fn interpolation_clock_slews_instead_of_hard_reanchoring() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(vec![object(3, 10, 0)]));
        replica.interpolation_clock = Some(95.0);
        replica.interpolation_clock_target = Some(94.0);
        replica.advance_interpolation_clock();
        assert_eq!(replica.interpolation_clock, Some(95.875));

        replica.interpolation_clock = Some(90.0);
        replica.interpolation_clock_target = Some(94.0);
        replica.advance_interpolation_clock();
        assert_eq!(replica.interpolation_clock, Some(91.125));
    }

    #[test]
    fn presentation_clock_server_tick_adds_remote_delay_and_floors() {
        let mut replica = Replica::new(7);
        assert_eq!(replica.presentation_clock_server_tick(), None);
        replica.interpolation_clock = Some(20.875);
        assert_eq!(replica.presentation_clock_server_tick(), Some(32));
        replica.interpolation_clock = Some(-11.25);
        assert_eq!(replica.presentation_clock_server_tick(), Some(0));
    }

    /// A synchronized clock must stay synchronized while updates are merely
    /// between refresh ticks. If the target did not advance with elapsed
    /// quanta, remote playback would alternate between slow drift and fast
    /// recovery, visibly stuttering high-speed ordnance on an otherwise clean
    /// link.
    #[test]
    fn synchronized_interpolation_clock_tracks_elapsed_quanta_without_sawtooth() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(vec![object(3, 10, 0)]));
        replica.interpolation_clock = Some(94.0);
        replica.interpolation_clock_target = Some(94.0);
        replica.advance_interpolation_clock();
        assert_eq!(replica.interpolation_clock, Some(95.0));
        assert_eq!(replica.interpolation_clock_target, Some(95.0));
        replica.advance_interpolation_clock();
        assert_eq!(replica.interpolation_clock, Some(96.0));
        assert_eq!(replica.interpolation_clock_target, Some(96.0));
    }

    #[test]
    fn expired_individual_sequence_gap_does_not_resync_while_updates_continue() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(vec![object(3, 10, 0)]));
        assert_eq!(replica.apply_delta(delta(1, 11, vec![object(3, 11, 0x1000)]), 100), ReplicaApplyOutcome::Applied);
        assert_eq!(replica.apply_delta(delta(3, 13, vec![object(3, 13, 0x3000)]), 100), ReplicaApplyOutcome::Applied);
        assert_eq!(replica.pending_missing_updates.len(), 1);
        replica.advance_interpolation_clock();
        // A fresh heartbeat proves the stream is alive. The already missing
        // fragment remains diagnostic bookkeeping until its reorder deadline.
        assert_eq!(replica.apply_delta(delta(4, 19, vec![object(3, 19, 0x4000)]), 100), ReplicaApplyOutcome::Applied);
        for _ in 0..UPDATE_REORDER_WINDOW_QUANTA - 1 {
            replica.advance_interpolation_clock();
        }
        assert!(replica.pending_missing_updates.is_empty(), "missing sequence did not expire");
        assert!(replica.resync_needed().is_none(), "an isolated fragment gap escalated to resync");
    }

    #[test]
    fn extended_update_starvation_requests_baseline_repair() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(baseline(vec![object(3, 10, 0)]));
        assert_eq!(replica.apply_delta(delta(1, 11, vec![object(3, 11, 0x1000)]), 100), ReplicaApplyOutcome::Applied);
        for _ in 0..RECOVERY_UPDATE_GAP_TICKS {
            replica.advance_interpolation_clock();
        }
        assert_eq!(replica.resync_needed(), Some(ReplicaResyncReason::SequenceGap));
    }

    #[test]
    fn prebaseline_packets_and_old_generations_are_stale() {
        let mut replica = Replica::new(7);
        let mut recycled = object(3, 10, 0);
        recycled.generation = 2;
        replica.apply_baseline(baseline(vec![recycled]));
        assert_eq!(replica.apply_delta(delta(1, 9, vec![object(3, 9, 0x1000)]), 100), ReplicaApplyOutcome::Stale);

        let mut old_generation = object(3, 11, 0x2000);
        old_generation.generation = 1;
        assert_eq!(replica.apply_delta(delta(1, 11, vec![old_generation]), 100), ReplicaApplyOutcome::Applied);
        assert_eq!(replica.object_state(3).unwrap().generation, 2);
        assert_eq!(replica.object_state(3).unwrap().x, 0);
    }

    #[test]
    fn repeated_event_ids_apply_once() {
        let mut replica = Replica::new(7);
        replica.apply_baseline(WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 7,
            baseline_id: 1,
            server_tick: 10,
            wind: cg_netproto::Wind::default(),
            objects: Vec::new(),
            lanes: Vec::new(),
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
        });
        let mut first = delta(1, 11, Vec::new());
        first.events.push(WorldEvent {
            event_id: 44,
            server_tick: 11,
            kind: event_kind::POSITIONAL_SOUND,
            object: ObjectRef::invalid(),
            x: 0,
            z: 0,
            alt: 0,
            a: 1,
            b: 2,
            payload: Vec::new(),
        });
        let mut second = delta(2, 12, Vec::new());
        second.events.push(first.events[0].clone());
        replica.apply_delta(first, 100);
        replica.apply_delta(second, 100);
        assert_eq!(replica.drain_events().len(), 1);
        assert_eq!(replica.stats.duplicate_events, 1);
    }
}
