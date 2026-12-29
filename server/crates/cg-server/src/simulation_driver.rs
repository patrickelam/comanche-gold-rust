//! Server input policy and fixed-tick simulation driver.
//!
//! Input is sequence-based and has no fixed input lead. Each lane continuously
//! tracks its newest axes/held levels while one-shot edge records are applied
//! exactly once, in sequence order, at most one per tick. The driver never
//! waits for missing input.

use cg_mission_build::MissionBuild;
use cg_core::sim::Sim;
use std::collections::{BTreeMap, HashMap, VecDeque};

/// Fixed server simulation tick rate. Matches the oracle mission tick.
pub const SERVER_TICK_HZ: u64 = 60;

/// Retained applied-input history, in ticks. At 60 Hz this is deep enough
/// for diagnostics and replay inspection without unbounded growth.
pub const SERVER_JOURNAL_RETENTION_TICKS: usize = 8192;

/// Neutral continuous state: centered cyclic/pedal axes and the collective
/// lever at its 0x80 midpoint. Byte 3 is an absolute collective position, not
/// a centered signed axis.
pub const NEUTRAL_RECORD: [u8; 8] = [0, 0, 0, 0x80, 0, 0, 0, 0];

/// Bounded exact-duplicate tolerance for recently applied edge records. The
/// client retransmits edge records until it observes the acknowledgement
/// frontier, so the server must recognize those copies after removal from
/// the pending queue.
const APPLIED_EDGE_MEMORY: usize = 64;
/// Backlog bound for sequence-ordered one-shot edges. At one edge per tick
/// this is more than four seconds of input; saturation is counted invalid
/// rather than growing lane memory without limit.
const PENDING_EDGE_CAP: usize = 256;
/// Bounded continuous-input hold. A lane whose continuous stream goes silent
/// keeps its newest axes for this many ticks so ordinary loss/jitter never
/// neutralizes a flying player; beyond it the lane flies neutral until input
/// resumes. Holding a full-collective climb indefinitely after a silent
/// failure is precisely the hazard this bound exists to remove when aircraft
/// fly near each other; one second is far beyond the retransmission cadence
/// yet short enough to bound an unattended departure from the fight.
pub const CONTINUOUS_HOLD_LIMIT_TICKS: u32 = 60;

/// Submission outcome for one validated wire input record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputVerdict {
    Accepted,
    Duplicate,
    ObsoleteContinuous,
    IgnoredDeparted,
    Invalid(&'static str),
}

/// Per-lane acknowledgement/application counters surfaced in
/// `INPUT_ACK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LaneAckState {
    pub newest_input_seq_seen: u32,
    pub newest_edge_seq_applied: u32,
    pub continuous_input_seq_applied: u32,
    pub dropped_invalid_inputs: u32,
}

/// Sequence-ordered input policy for one player lane. This type is pure and
/// independently unit-testable: it owns no sim and no network state.
#[derive(Debug, Default, Clone)]
pub struct InputPolicy {
    newest_continuous: Option<(u32, [u8; 8])>,
    pending_edges: BTreeMap<u32, [u8; 8]>,
    recently_applied: HashMap<u32, [u8; 8]>,
    applied_order: VecDeque<u32>,
    newest_edge_seen: u32,
    newest_edge_applied: u32,
    continuous_applied: u32,
    invalid_inputs: u32,
    departed: bool,
    /// Ticks since the newest continuous record was accepted. Resolved once
    /// per `resolve_tick`; saturating so a long-silent lane simply stays
    /// neutralized rather than wrapping back into held-input behavior.
    continuous_silence: u32,
}

impl InputPolicy {
    /// Submit one wire-decoded record. Continuous and edge records occupy
    /// independent dense sequence spaces (the wire flag is validated against
    /// the packed record before this layer). Duplicate retransmission is
    /// benign; conflicting reuse of a sequence inside its own space is
    /// invalid. Edge axes are deliberately not continuous state: the client
    /// pairs every edge with a continuous-only record for that quantum, and
    /// accepting axes from a retransmitted old edge would regress the stick.
    pub fn submit(&mut self, input_seq: u32, record: [u8; 8]) -> InputVerdict {
        if self.departed {
            return InputVerdict::IgnoredDeparted;
        }
        if input_seq == 0 {
            self.invalid_inputs = self.invalid_inputs.saturating_add(1);
            return InputVerdict::Invalid("input sequence zero is the empty frontier");
        }
        let has_edge = cg_netproto::record_has_edge(record);
        if has_edge {
            if self
                .pending_edges
                .get(&input_seq)
                .is_some_and(|existing| *existing != record)
                || self
                    .recently_applied
                    .get(&input_seq)
                    .is_some_and(|existing| *existing != record)
            {
                self.invalid_inputs = self.invalid_inputs.saturating_add(1);
                return InputVerdict::Invalid("conflicting edge sequence reuse");
            }
            if self.pending_edges.get(&input_seq) == Some(&record)
                || self.recently_applied.get(&input_seq) == Some(&record)
                || input_seq <= self.newest_edge_applied
            {
                return InputVerdict::Duplicate;
            }
            if self.pending_edges.len() >= PENDING_EDGE_CAP {
                self.invalid_inputs = self.invalid_inputs.saturating_add(1);
                return InputVerdict::Invalid("pending edge queue full");
            }
            self.newest_edge_seen = self.newest_edge_seen.max(input_seq);
            self.pending_edges.insert(input_seq, record);
            return InputVerdict::Accepted;
        }

        if let Some((seen_seq, seen_record)) = self.newest_continuous {
            if seen_seq == input_seq {
                if seen_record != record {
                    self.invalid_inputs = self.invalid_inputs.saturating_add(1);
                    return InputVerdict::Invalid("conflicting continuous sequence reuse");
                }
                return InputVerdict::Duplicate;
            }
        }
        if self
            .newest_continuous
            .map(|(seq, _)| input_seq > seq)
            .unwrap_or(true)
        {
            self.newest_continuous = Some((input_seq, record));
            self.continuous_silence = 0;
            InputVerdict::Accepted
        } else {
            // A late continuous-only packet is obsolete by definition. It is
            // not an invalid retransmission because reordering is expected;
            // newest axes must simply win within the continuous sequence
            // space.
            InputVerdict::ObsoleteContinuous
        }
    }

    /// Resolve the record for the current server tick. At most one pending
    /// edge is consumed; its edge fields are merged onto the newest continuous
    /// axes/held levels rather than resurrecting stale stick positions.
    ///
    /// Continuous hold is bounded: while the stream is silent the newest axes
    /// fly for up to `CONTINUOUS_HOLD_LIMIT_TICKS` so jitter/loss bursts are
    /// invisible, then the lane neutralizes until input resumes. A late
    /// continuous sample is still obsolete by sequence even while the lane is
    /// neutralized, because neutralization is a freshness decision rather
    /// than input reordering.
    pub fn resolve_tick(&mut self) -> [u8; 8] {
        self.continuous_silence = self.continuous_silence.saturating_add(1);
        let continuous = if self.departed || self.continuous_silence > CONTINUOUS_HOLD_LIMIT_TICKS {
            None
        } else {
            self.newest_continuous
        };
        let base = continuous.map(|(_, record)| record).unwrap_or(NEUTRAL_RECORD);
        if continuous.is_some_and(|(seq, _)| seq > self.continuous_applied) {
            self.continuous_applied = continuous.map(|(seq, _)| seq).unwrap_or(self.continuous_applied);
        }
        if let Some((&edge_seq, &edge_record)) = self.pending_edges.iter().next() {
            // Edge sequences are dense within their own wire space. Applying
            // only the exact next sequence is what turns retransmission into
            // at-least-once delivery with exactly-once effect: a later edge
            // may queue while a lost predecessor is retransmitted, but it
            // cannot pass that predecessor and cause the late copy to be
            // discarded by the applied frontier.
            let expected_next = self.newest_edge_applied.saturating_add(1);
            if edge_seq == expected_next {
                self.pending_edges.remove(&edge_seq);
                self.remember_applied_edge(edge_seq, edge_record);
                self.newest_edge_applied = edge_seq;
                return cg_netproto::merge_edge_onto_continuous(base, edge_record);
            }
        }
        cg_netproto::continuous_part(base)
    }

    fn remember_applied_edge(&mut self, seq: u32, record: [u8; 8]) {
        self.recently_applied.insert(seq, record);
        self.applied_order.push_back(seq);
        while self.applied_order.len() > APPLIED_EDGE_MEMORY {
            if let Some(old) = self.applied_order.pop_front() {
                self.recently_applied.remove(&old);
            }
        }
    }

    /// Disconnect policy: continuous input becomes neutral immediately, but
    /// already queued edge records drain exactly once. No new submissions are
    /// accepted for the departed lane.
    pub fn mark_departed(&mut self) {
        self.departed = true;
        self.newest_continuous = None;
    }

    /// Reset the lane's input sequence contract for a new occupant of the
    /// same START slot. The helicopter and its authoritative damage/position
    /// persist in the sim; only transport/input bookkeeping is reinitialized.
    /// Without this reset a reconnected client's sequence 1 would compare
    /// against the departed connection's monotonic frontier and be discarded
    /// as obsolete.
    pub fn reset_for_rejoin(&mut self) {
        *self = Self::default();
    }

    pub fn pending_edge_count(&self) -> usize {
        self.pending_edges.len()
    }

    pub fn ack_state(&self) -> LaneAckState {
        LaneAckState {
            // Diagnostic transport watermark only. The continuous and edge
            // sequence spaces are independent, so correctness uses the two
            // explicit applied frontiers below rather than this raw maximum.
            newest_input_seq_seen: self
                .newest_continuous
                .map(|(seq, _)| seq)
                .unwrap_or(0)
                .max(self.newest_edge_seen),
            newest_edge_seq_applied: self.newest_edge_applied,
            continuous_input_seq_applied: self.continuous_applied,
            dropped_invalid_inputs: self.invalid_inputs,
        }
    }

    pub fn note_transport_invalid(&mut self) {
        self.invalid_inputs = self.invalid_inputs.saturating_add(1);
    }
}

/// One exact applied-input journal row, in lane order. This remains the
/// deterministic replay truth even though input arrival is realtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalRow {
    pub tick: u64,
    pub epoch: u32,
    pub records: Vec<[u8; 8]>,
}

/// The server-authoritative world driver. It consumes the shared
/// server mission-construction output.
pub struct SimulationDriver {
    pub sim: Sim,
    pub tick: u64,
    pub epoch: u32,
    player_count: usize,
    lanes: Vec<InputPolicy>,
    journal: VecDeque<JournalRow>,
    pub journal_capacity: usize,
    death_policy: String,
    dead_since: std::collections::HashMap<usize, i64>,
}

impl SimulationDriver {
    pub fn new(build: MissionBuild, epoch: u32, death_policy: &str) -> Self {
        let player_count = build.player_object_ids.len();
        Self {
            sim: build.sim,
            tick: 0,
            epoch,
            player_count,
            lanes: vec![InputPolicy::default(); player_count],
            journal: VecDeque::new(),
            journal_capacity: SERVER_JOURNAL_RETENTION_TICKS,
            death_policy: death_policy.to_string(),
            dead_since: HashMap::new(),
        }
    }

    pub fn player_count(&self) -> usize {
        self.player_count
    }

    pub fn submit_input(&mut self, lane: usize, input_seq: u32, record: [u8; 8]) -> InputVerdict {
        let Some(policy) = self.lanes.get_mut(lane) else {
            return InputVerdict::Invalid("unknown lane");
        };
        policy.submit(input_seq, record)
    }

    pub fn note_invalid_input(&mut self, lane: Option<usize>) {
        if let Some(policy) = lane.and_then(|lane| self.lanes.get_mut(lane)) {
            policy.note_transport_invalid();
        }
    }

    pub fn mark_slot_departed(&mut self, lane: usize) {
        if let Some(policy) = self.lanes.get_mut(lane) {
            policy.mark_departed();
        }
    }

    pub fn reset_slot_for_rejoin(&mut self, lane: usize) {
        if let Some(policy) = self.lanes.get_mut(lane) {
            policy.reset_for_rejoin();
        }
    }

    /// Resolve this tick's lane inputs, step the sim, journal exactly what
    /// was applied, and apply the lobby death policy. Presentation queues are
    /// deliberately not drained here; the epoch/projection layer drains them
    /// after this method so draining cannot affect gameplay state.
    pub fn step(&mut self) -> Vec<[u8; 8]> {
        let records: Vec<[u8; 8]> = self
            .lanes
            .iter_mut()
            .map(InputPolicy::resolve_tick)
            .collect();
        self.journal.push_back(JournalRow {
            tick: self.tick,
            epoch: self.epoch,
            records: records.clone(),
        });
        while self.journal.len() > self.journal_capacity {
            self.journal.pop_front();
        }
        self.sim.step_multiplayer(&records);
        self.apply_death_policy(&records);
        self.tick += 1;
        records
    }

    /// Post-step player-death policy for the server-owned simulation.
    fn apply_death_policy(&mut self, records: &[[u8; 8]]) {
        let sim = &mut self.sim;
        if sim.mission_state != 0 || sim.player_slots.len() < 2 {
            self.dead_since.clear();
            return;
        }
        let lane_dead = |sim: &Sim, lane: usize| {
            sim.player_slot_object(lane)
                .and_then(|id| sim.objects.get(id))
                .map(|object| !object.alive || object.hull <= 0)
                .unwrap_or(false)
        };
        match self.death_policy.as_str() {
            "hardcore_wipe" => {
                if (0..sim.player_slots.len()).any(|lane| lane_dead(sim, lane)) {
                    sim.mission_state = 3;
                    // Hardcore death is terminal for the whole epoch, not
                    // merely a loss banner that surviving lanes can ignore
                    // while continuing to fly. Replicate the shared loss
                    // state together with the end-of-mission latch so every
                    // peer advances to the debrief.
                    sim.force_mission_end();
                }
                self.dead_since.clear();
            }
            "spectate_until_wipe" => {
                let lanes = sim.player_slots.len();
                if (0..lanes).all(|lane| lane_dead(sim, lane)) {
                    sim.mission_state = 3;
                }
                for lane in 0..lanes {
                    if lane_dead(sim, lane) {
                        self.dead_since.entry(lane).or_insert(sim.tick);
                    }
                }
            }
            _ => {
                if sim.mp_respawn_points.is_empty()
                    && (0..sim.player_slots.len()).any(|lane| lane_dead(sim, lane))
                {
                    sim.mission_state = 3;
                }
                for lane in 0..sim.player_slots.len() {
                    if !lane_dead(sim, lane) {
                        self.dead_since.remove(&lane);
                        continue;
                    }
                    let since = *self.dead_since.entry(lane).or_insert(sim.tick);
                    if sim.tick - since < 0xc {
                        continue;
                    }
                    let requested = records
                        .get(lane)
                        .map(|record| {
                            cg_core::OracleControlFrame::new(*record)
                                .special_command()
                                .map(|command| command.tag)
                                == Some(cg_core::OracleControlFrame::COMMAND_RESPAWN_REQUEST)
                        })
                        .unwrap_or(false);
                    if requested {
                        self.dead_since.remove(&lane);
                        sim.mp_respawn_player(lane);
                    }
                }
            }
        }
    }

    pub fn ack_states(&self) -> Vec<LaneAckState> {
        self.lanes.iter().map(InputPolicy::ack_state).collect()
    }

    pub fn journal_len(&self) -> usize {
        self.journal.len()
    }

    /// Exact retained applied-input rows, oldest first. These rows are the
    /// deterministic replay contract: network arrival order is transport
    /// history, while the journal is the authoritative input truth.
    pub fn journal_rows(&self) -> impl Iterator<Item = &JournalRow> {
        self.journal.iter()
    }

    /// Validation/replay entry point for already-journaled authoritative
    /// records. Normal epoch ticking must use `step` so resolution and
    /// journaling stay coupled; this method exists so tests and tooling can
    /// prove that retained journal rows reproduce the same server sim.
    pub fn replay_applied_records(&mut self, records: &[[u8; 8]]) {
        assert_eq!(
            records.len(),
            self.player_count,
            "journal row lane count mismatch"
        );
        self.sim.step_multiplayer(records);
        self.apply_death_policy(records);
        self.tick += 1;
    }

    pub fn pending_inputs(&self) -> usize {
        self.lanes.iter().map(InputPolicy::pending_edge_count).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn continuous(seq_byte: u8) -> [u8; 8] {
        [seq_byte, 2, 3, 0x80, 0, 0, 0x80, 0xc1]
    }

    fn edge() -> [u8; 8] {
        [0x7f, 2, 3, 0xff, 1, 0x20, 0x85, 0xf1]
    }

    fn player_object() -> cg_core::Object {
        cg_core::Object {
            generation: 0,
            alive: true,
            behavior: cg_core::object::Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt: 0,
            flags: cg_core::object_flags::VALID,
            damage: 0,
            hull: 500,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
        }
    }

    fn two_lane_driver(death_policy: &str) -> (SimulationDriver, [cg_core::ObjectId; 2]) {
        let mut sim = Sim::new();
        let slot0 = sim.objects.spawn_player(player_object());
        let slot1 = sim.objects.spawn_player(player_object());
        sim.init_player_slots(&[slot0, slot1], 0);
        (
            SimulationDriver {
                sim,
                tick: 0,
                epoch: 1,
                player_count: 2,
                lanes: vec![InputPolicy::default(), InputPolicy::default()],
                journal: VecDeque::new(),
                journal_capacity: SERVER_JOURNAL_RETENTION_TICKS,
                death_policy: death_policy.to_string(),
                dead_since: HashMap::new(),
            },
            [slot0, slot1],
        )
    }

    #[test]
    fn hardcore_first_death_latches_shared_loss_and_mission_end() {
        let (mut driver, [_, slot1]) = two_lane_driver("hardcore_wipe");
        driver.sim.objects.get_mut(slot1).unwrap().hull = 0;
        driver.apply_death_policy(&[NEUTRAL_RECORD, NEUTRAL_RECORD]);

        assert_eq!(driver.sim.mission_state, 3);
        assert!(
            driver.sim.mission_ended(),
            "hardcore loss must end the epoch for surviving lanes rather than leaving them airborne"
        );
    }

    #[test]
    fn spectate_wipe_shared_loss_does_not_use_hardcore_end_latch() {
        let (mut driver, [slot0, slot1]) = two_lane_driver("spectate_until_wipe");
        driver.sim.objects.get_mut(slot0).unwrap().hull = 0;
        driver.sim.objects.get_mut(slot1).unwrap().hull = 0;
        driver.apply_death_policy(&[NEUTRAL_RECORD, NEUTRAL_RECORD]);

        assert_eq!(driver.sim.mission_state, 3);
        assert!(!driver.sim.mission_ended());
    }

    #[test]
    fn duplicate_edge_is_exactly_once_and_merges_new_axes() {
        let mut policy = InputPolicy::default();
        let edge = edge();
        assert_eq!(policy.submit(1, edge), InputVerdict::Accepted);
        assert_eq!(policy.submit(1, continuous(9)), InputVerdict::Accepted);
        assert_eq!(policy.submit(1, edge), InputVerdict::Duplicate);
        let first = policy.resolve_tick();
        assert_eq!(&first[..4], &[9, 2, 3, 0x80], "newest continuous axes win");
        assert_eq!(first[4], 1);
        assert_eq!(first[5], 0x20);
        let second = policy.resolve_tick();
        assert_eq!(second[4], 0, "edge must not fire twice");
        assert_eq!(second[5], 0);
        assert_eq!(policy.submit(1, edge), InputVerdict::Duplicate);
    }

    #[test]
    fn multiple_edges_apply_one_per_tick_in_sequence_order() {
        let mut policy = InputPolicy::default();
        let mut first = edge();
        first[4] = 1;
        let mut second = edge();
        second[4] = 2;
        assert_eq!(policy.submit(2, second), InputVerdict::Accepted);
        assert_eq!(policy.resolve_tick()[4], 0, "edge 2 waits for missing dense predecessor");
        assert_eq!(policy.submit(1, first), InputVerdict::Accepted);
        assert_eq!(policy.resolve_tick()[4], 1);
        assert_eq!(policy.resolve_tick()[4], 2);
        assert_eq!(policy.resolve_tick()[4], 0);
    }

    #[test]
    fn missing_input_never_blocks_and_late_continuous_is_obsolete() {
        let mut policy = InputPolicy::default();
        assert_eq!(policy.resolve_tick(), NEUTRAL_RECORD);
        assert_eq!(policy.submit(8, continuous(8)), InputVerdict::Accepted);
        assert_eq!(policy.submit(6, continuous(6)), InputVerdict::ObsoleteContinuous);
        assert_eq!(policy.resolve_tick()[0], 8);
    }

    #[test]
    fn silent_continuous_stream_neutralizes_after_bounded_hold() {
        let mut policy = InputPolicy::default();
        assert_eq!(policy.submit(1, continuous(1)), InputVerdict::Accepted);
        // The newest axes fly through the whole bounded-hold window: ordinary
        // loss and jitter must never neutralize an actively flying player.
        for _ in 0..CONTINUOUS_HOLD_LIMIT_TICKS {
            assert_eq!(policy.resolve_tick()[0], 1, "held input must survive the jitter window");
        }
        assert_eq!(
            policy.resolve_tick(),
            NEUTRAL_RECORD,
            "a silent lane must not hold its last axes indefinitely"
        );
        // Resumption is immediate: the next fresh continuous sample restores
        // control without any reconnect ceremony.
        assert_eq!(policy.submit(2, continuous(2)), InputVerdict::Accepted);
        assert_eq!(policy.resolve_tick()[0], 2);
    }

    #[test]
    fn edge_frontier_never_reapplies_a_passed_sequence() {
        let mut policy = InputPolicy::default();
        let mut first = edge();
        first[4] = 1;
        assert_eq!(policy.submit(1, first), InputVerdict::Accepted);
        assert_eq!(policy.resolve_tick()[4], 1);
        // Push the exact-record duplicate cache past its bounded retention.
        // The monotonic applied-edge frontier is the permanent exactly-once
        // guard after that small eviction window.
        for seq in 2..(2 + APPLIED_EDGE_MEMORY as u32 + 1) {
            let mut next = edge();
            next[4] = 2;
            assert_eq!(policy.submit(seq, next), InputVerdict::Accepted);
            assert_eq!(policy.resolve_tick()[4], 2);
        }
        assert_eq!(policy.submit(1, first), InputVerdict::Duplicate);
        assert_eq!(policy.resolve_tick()[4], 0, "an old edge copy must not apply a second time");
    }

    #[test]
    fn departed_lane_neutralizes_continuous_but_drains_queued_edges() {
        let mut policy = InputPolicy::default();
        let edge = edge();
        policy.submit(1, continuous(9));
        policy.submit(1, edge);
        policy.mark_departed();
        let merged = policy.resolve_tick();
        assert_eq!(&merged[..4], &NEUTRAL_RECORD[..4]);
        assert_eq!(merged[4], 1);
        assert_eq!(policy.resolve_tick(), NEUTRAL_RECORD);
        assert_eq!(policy.submit(3, continuous(3)), InputVerdict::IgnoredDeparted);
    }

    #[test]
    fn edge_record_axes_do_not_regress_continuous_state() {
        let mut policy = InputPolicy::default();
        let edge = edge();
        policy.submit(1, continuous(9));
        assert_eq!(policy.submit(1, edge), InputVerdict::Accepted);
        let first = policy.resolve_tick();
        assert_eq!(&first[..4], &continuous(9)[..4], "the paired continuous record owns axes");
        assert_eq!(first[4], 1, "the edge content still applies exactly once");
        let second = policy.resolve_tick();
        assert_eq!(&second[..4], &continuous(9)[..4], "continuous axes persist after the edge drains");

        let mut policy = InputPolicy::default();
        policy.submit(1, continuous(9));
        let parameter = 42u32.to_le_bytes();
        let command = [
            parameter[0], parameter[1], parameter[2], parameter[3],
            0,
            (cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER << 1) | 1,
            0,
            0,
        ];
        assert_eq!(policy.submit(1, command), InputVerdict::Accepted);
        let applied = policy.resolve_tick();
        assert_eq!(&applied[..4], &parameter, "command parameter reaches the sim");
        let next = policy.resolve_tick();
        assert_eq!(next[0], 9, "parameter command must not overwrite the continuous lane");
        assert_eq!(next[3], 0x80);
    }

    #[test]
    fn conflicting_sequence_reuse_is_invalid_not_applied() {
        let mut policy = InputPolicy::default();
        assert_eq!(policy.submit(3, continuous(3)), InputVerdict::Accepted);
        assert!(matches!(
            policy.submit(3, continuous(4)),
            InputVerdict::Invalid(_)
        ));
        assert_eq!(policy.ack_state().dropped_invalid_inputs, 1);
        assert_eq!(policy.resolve_tick()[0], 3);
    }

    #[test]
    fn applied_edge_frontier_survives_exact_record_memory_eviction() {
        let mut policy = InputPolicy::default();
        let mut first_record = edge();
        for seq in 1..=(APPLIED_EDGE_MEMORY as u32 + 1) {
            let mut record = edge();
            record[4] = (seq as u8 & 0x0f).max(1);
            if seq == 1 {
                first_record = record;
            }
            assert_eq!(policy.submit(seq, record), InputVerdict::Accepted);
            let _ = policy.resolve_tick();
        }
        assert_eq!(policy.ack_state().newest_edge_seq_applied, APPLIED_EDGE_MEMORY as u32 + 1);
        assert!(!policy.recently_applied.contains_key(&1), "test requires memory eviction");
        assert_eq!(policy.submit(1, first_record), InputVerdict::Duplicate);
        assert_eq!(policy.pending_edge_count(), 0, "evicted edge must never be applied twice");
    }
}
