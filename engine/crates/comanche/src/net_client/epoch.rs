//! Thin-client input sequencing and bounded world-state queues.

use super::transport::{encode_frame, ty, write_frame, Frame};
use super::{NetClient, NetSession};
use crate::prediction::{PredictionEnvironment, ReconciliationReport};
use crate::replica::ReplicaApplyOutcome;
use std::time::Duration;
use web_time::Instant;

pub(super) struct QueuedFrame {
    pub(super) payload: Vec<u8>,
    pub(super) payload_len: usize,
    pub(super) received_at: Instant,
}

pub(super) struct QueuedDelta {
    pub(super) delta: cg_netproto::WorldDelta,
    pub(super) payload_len: usize,
    pub(super) received_at: Instant,
}

pub(super) struct QueuedBaselinePayload {
    pub(super) canonical: Vec<u8>,
    pub(super) received_at: Instant,
}

/// Queue/age snapshot used by correlated frame diagnostics. Ages are queue
/// residence time since release into the client-visible ingress stream, not
/// network RTT or artificial impairment transit.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct QueueMetrics {
    pub(crate) raw_len: usize,
    pub(crate) raw_oldest_age_us: u64,
    pub(crate) decoded_len: usize,
    pub(crate) decoded_oldest_age_us: u64,
    pub(crate) baseline_payload_len: usize,
    pub(crate) baseline_payload_oldest_age_us: u64,
    pub(crate) baseline_decoder_active: bool,
    pub(crate) decoded_baseline_len: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DecodeReport {
    pub(crate) packets: u32,
    pub(crate) bytes: u32,
    pub(crate) micros: u64,
    pub(crate) budget_exhausted: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BaselineDecodeReport {
    pub(crate) steps: u32,
    pub(crate) micros: u64,
    pub(crate) completed: u32,
    pub(crate) budget_exhausted: bool,
}

/// Wall-clock budget for queued-state decode/application in one
/// presented quantum. This bounds presentation scheduling only; ordering and
/// correctness are carried by the protocol/replica. At least one queued unit
/// is still processed after exhaustion so the backlog drains fairly instead
/// of being stranded.
const SERVICE_BUDGET: Duration = Duration::from_micros(1200);

/// Correlated evidence produced by one network-service pass. Times
/// are wall-clock microseconds spent on the calling display thread; packet
/// ages are queue residence since ingress, not network RTT.
#[derive(Debug, Default)]
pub(crate) struct ServiceReport {
    pub(crate) events: Vec<cg_netproto::WorldEvent>,
    pub(crate) baseline_decode: BaselineDecodeReport,
    pub(crate) delta_decode: DecodeReport,
    pub(crate) baseline_apply_micros: u64,
    pub(crate) delta_apply_micros: u64,
    pub(crate) rebase_micros: u64,
    pub(crate) baselines_applied: u32,
    pub(crate) deltas_processed: u32,
    pub(crate) deltas_applied: u32,
    pub(crate) delta_bytes_applied: u32,
    pub(crate) coherent_delta_packets: u32,
    pub(crate) coherent_delta_bytes: u32,
    pub(crate) ordnance_priority_delta_packets: u32,
    pub(crate) ordnance_priority_delta_bytes: u32,
    pub(crate) lane_priority_delta_packets: u32,
    pub(crate) lane_priority_delta_bytes: u32,
    pub(crate) continuation_delta_packets: u32,
    pub(crate) continuation_delta_bytes: u32,
    pub(crate) accepted_update: bool,
    pub(crate) reconciliation: Option<ReconciliationReport>,
    pub(crate) resync_requested: bool,
    pub(crate) resync_pending: bool,
    pub(crate) budget_exhausted: bool,
    pub(crate) queues: QueueMetrics,
    pub(crate) newest_server_tick: u64,
    /// Per-service-pass remote-object sample mode counts (not cumulative
    /// replica lifetimes). These distinguish interpolation, extrapolation,
    /// and endpoint hold independently of aggregate object count.
    pub(crate) remote_interp_quanta: u64,
    pub(crate) remote_extrap_quanta: u64,
    pub(crate) remote_hold_quanta: u64,
}

/// Raw complete-frame payloads retained before budgeted decode. This is deep
/// enough for several object-heavy update bursts plus impairment reordering.
/// Overflow prefers obsolete transform-only datagrams because entries are
/// complete states; event-carrying datagrams are preserved whenever possible
/// because their stable-id effects cannot be reconstructed from transforms.
const UDP_RAW_QUEUE_CAP: usize = 256;
/// Decoded datagrams retained before application. The wider split window keeps
/// fragments of one object-heavy tick together without allowing a stalled
/// renderer to accumulate unlimited display-thread work.
const DECODED_DELTA_QUEUE_CAP: usize = 96;

/// Uplink starvation bound for the UDP-preferred input path. Input
/// acknowledgements and lane snapshots arrive at 20 Hz or better on a healthy
/// downlink, so one second without applied-frontier progress while inputs are
/// outstanding is twenty missed observations rather than ordinary jitter.
const UDP_INPUT_STALL: Duration = Duration::from_secs(1);

/// Client-side health state for the UDP-preferred input uplink.
/// Once the applied continuous frontier stops advancing while server traffic
/// still arrives, all input moves to the already-supported TCP path.
/// Sequence spaces are unchanged: the same `input_seq` and record bytes are
/// simply carried by the other transport.
#[derive(Default)]
pub(super) struct UdpInputFallback {
    newest_sent_continuous: Option<u32>,
    last_applied_frontier: Option<u32>,
    stall_started: Option<Instant>,
    fallback_to_tcp: bool,
}

impl UdpInputFallback {
    fn note_sent_continuous(&mut self, input_seq: u32) {
        self.newest_sent_continuous = Some(input_seq);
    }

    fn tcp_fallback(&self) -> bool {
        self.fallback_to_tcp
    }

    /// Preserve a learned blackhole across mission epochs on this connection
    /// while clearing sequence/frontier observations owned by the old epoch.
    pub(super) fn reset_epoch(&mut self) {
        self.newest_sent_continuous = None;
        self.last_applied_frontier = None;
        self.stall_started = None;
    }

    fn sequence_is_behind(candidate: u32, frontier: u32) -> bool {
        candidate != frontier && frontier.wrapping_sub(candidate) < (1 << 31)
    }

    /// Observe an applied-input frontier from a fresh acknowledgement or
    /// accepted lane snapshot. Returns true exactly on the transition into
    /// TCP fallback so callers can log once.
    fn note_applied_frontier_at(&mut self, frontier: u32, now: Instant) -> bool {
        if self.fallback_to_tcp {
            return false;
        }
        let Some(sent) = self.newest_sent_continuous else {
            return false;
        };
        let Some(last) = self.last_applied_frontier else {
            self.last_applied_frontier = Some(frontier);
            return false;
        };
        if Self::sequence_is_behind(frontier, last) {
            return false;
        }
        if frontier != last {
            self.last_applied_frontier = Some(frontier);
            self.stall_started = None;
            return false;
        }
        if sent == frontier {
            self.stall_started = None;
            return false;
        }
        let started = self.stall_started.get_or_insert(now);
        if now.duration_since(*started) >= UDP_INPUT_STALL {
            self.fallback_to_tcp = true;
            return true;
        }
        false
    }
}

impl NetClient {
    /// Emit one small latency-sensitive frame UDP-first. Sequenced
    /// input does not need a blind duplicate for every continuous
    /// sample: newer axes supersede lost
    /// older axes every quantum, while edge records are retransmitted by
    /// the mission runtime until acknowledged.
    fn send_hot_frame(&mut self, frame: Frame) -> Result<(), String> {
        match &self.udp {
            Some((sock, target)) => {
                if self.impairment.drops() {
                    return Ok(());
                }
                let frame_bytes = encode_frame(&frame);
                let latency = self.impairment.latency();
                if latency.is_zero() {
                    let _ = sock.send_to(&frame_bytes, *target);
                } else {
                    self.udp_tx_delay
                        .push_back((Instant::now() + latency, frame_bytes));
                    self.transport_diagnostics.udp_tx_delay_max = self
                        .transport_diagnostics
                        .udp_tx_delay_max
                        .max(self.udp_tx_delay.len());
                }
                Ok(())
            }
            None => write_frame(&mut self.stream, &frame),
        }
    }

    /// Publish one sequenced input quantum. Epoch is explicit and
    /// there is intentionally no input-lead tick in this protocol family.
    pub fn send_input(
        &mut self,
        epoch: u32,
        input_seq: u32,
        record: [u8; 8],
    ) -> Result<(), String> {
        self.send_input_with_space(
            epoch,
            input_seq,
            record,
            !cg_netproto::record_has_edge(record),
        )
    }

    /// Transport-selecting input publication. `continuous_space` identifies
    /// the newest-wins sequence space used by uplink-health monitoring; edge
    /// records keep their independent dense sequence space and are never
    /// used as stall evidence.
    fn send_input_with_space(
        &mut self,
        epoch: u32,
        input_seq: u32,
        record: [u8; 8],
        continuous_space: bool,
    ) -> Result<(), String> {
        let input = cg_netproto::Input::new(epoch, input_seq, record);
        let frame = Frame {
            ty: ty::INPUT,
            payload: cg_netproto::encode_input(&input),
        };
        if self.udp.is_some() && !self.udp_input_fallback.tcp_fallback() {
            self.send_hot_frame(frame)?;
            if continuous_space {
                self.udp_input_fallback.note_sent_continuous(input_seq);
            }
        } else {
            write_frame(&mut self.stream, &frame)?;
        }
        Ok(())
    }

    /// Acknowledge successful application of a complete canonical baseline.
    pub fn send_baseline_ack(
        &mut self,
        epoch: u32,
        baseline_id: u32,
        applied_server_tick: u64,
    ) -> Result<(), String> {
        let ack = cg_netproto::BaselineAck {
            codec_version: cg_netproto::CODEC_VERSION,
            epoch,
            baseline_id,
            applied_server_tick,
        };
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::BASELINE_ACK,
                payload: cg_netproto::encode_baseline_ack(&ack),
            },
        )
    }

    /// Ask the server for a fresh baseline. TCP keeps the rare recovery
    /// request reliable even while world datagrams use lossy UDP.
    pub fn send_resync_req(
        &mut self,
        epoch: u32,
        last_baseline_id: u32,
        highest_update_seq_seen: u64,
        reason: u8,
    ) -> Result<(), String> {
        let request = cg_netproto::ResyncRequest {
            codec_version: cg_netproto::CODEC_VERSION,
            epoch,
            last_baseline_id,
            highest_update_seq_seen,
            reason,
        };
        write_frame(
            &mut self.stream,
            &Frame {
                ty: ty::RESYNC_REQ,
                payload: cg_netproto::encode_resync_request(&request),
            },
        )
    }

    /// Queue one complete wire frame for budgeted decode. The queue is
    /// bounded; overflow drops oldest complete-state transform traffic, while
    /// input acknowledgements and lifecycle frames never pass through it.
    pub(super) fn queue_world_payload(&mut self, payload: Vec<u8>, received_at: Instant) {
        let payload_len = payload.len();
        self.udp_raw.push_back(QueuedFrame {
            payload,
            payload_len,
            received_at,
        });
        self.transport_diagnostics.udp_raw_queue_max = self
            .transport_diagnostics
            .udp_raw_queue_max
            .max(self.udp_raw.len());
        while self.udp_raw.len() > UDP_RAW_QUEUE_CAP {
            // Transform-only datagrams are obsolete as soon as any newer
            // complete-state datagram exists. Event-bearing datagrams are not
            // reconstructible that way, so overflow scans for a transform-only
            // victim instead of blindly removing the oldest event carrier.
            // A pathological backlog consisting entirely of event carriers
            // still has to respect the bound; in that case the oldest copy is
            // dropped explicitly and the stable-id repetition window or resync
            // path is responsible for recovery.
            let drop_index = self
                .udp_raw
                .iter()
                .position(|frame| {
                    cg_netproto::world_delta_header_event_count(&frame.payload)
                        .is_none_or(|count| count == 0)
                })
                .unwrap_or(0);
            let dropped = self.udp_raw.remove(drop_index).unwrap();
            self.transport_diagnostics.udp_raw_queue_drops += 1;
            if cg_netproto::world_delta_header_event_count(&dropped.payload).unwrap_or(0) != 0 {
                self.transport_diagnostics.world_event_packet_drops += 1;
            }
        }
    }

    /// Decode raw world datagrams in ingress order until `deadline`.
    /// At least one queued datagram is decoded when the queue is nonempty, so
    /// an overloaded host still makes forward progress; the budget only
    /// prevents one burst from monopolizing the display thread.
    pub(crate) fn decode_deltas_until(&mut self, deadline: Instant) -> DecodeReport {
        let start = Instant::now();
        let mut report = DecodeReport::default();
        while let Some(raw) = self.udp_raw.pop_front() {
            report.packets += 1;
            report.bytes += raw.payload_len as u32;
            if let Ok(delta) = cg_netproto::decode_world_delta(&raw.payload) {
                self.deltas.push_back(QueuedDelta {
                    delta,
                    payload_len: raw.payload_len,
                    received_at: raw.received_at,
                });
                self.transport_diagnostics.delta_queue_max = self
                    .transport_diagnostics
                    .delta_queue_max
                    .max(self.deltas.len());
                while self.deltas.len() > DECODED_DELTA_QUEUE_CAP {
                    let drop_index = self
                        .deltas
                        .iter()
                        .position(|queued| queued.delta.events.is_empty())
                        .unwrap_or(0);
                    let dropped = self.deltas.remove(drop_index).unwrap();
                    self.transport_diagnostics.delta_queue_drops += 1;
                    if !dropped.delta.events.is_empty() {
                        self.transport_diagnostics.world_event_packet_drops += 1;
                    }
                }
            }
            if !self.udp_raw.is_empty() && Instant::now() >= deadline {
                report.budget_exhausted = true;
                self.transport_diagnostics.decode_budget_exhaustions += 1;
                break;
            }
        }
        report.micros = start.elapsed().as_micros() as u64;
        report
    }

    /// Continue the staged baseline decode until `deadline`. If a newer
    /// canonical payload completed on TCP while an older one was decoding,
    /// the older partial decode is discarded before any byte of it became
    /// visible; the newer complete baseline is still applied atomically.
    pub(crate) fn decode_baseline_until(
        &mut self,
        deadline: Instant,
    ) -> BaselineDecodeReport {
        let start = Instant::now();
        let mut report = BaselineDecodeReport::default();
        loop {
            if !self.baseline_payloads.is_empty() {
                // A complete baseline is a full world reset. Given several
                // recovery copies, only the newest can improve convergence;
                // older partial work is superseded before exposure.
                let newest = self.baseline_payloads.pop_back().unwrap();
                let superseded = self.baseline_payloads.len();
                self.baseline_payloads.clear();
                self.transport_diagnostics.baseline_queue_drops += superseded as u64;
                self.baseline_decoder = Some(cg_netproto::IncrementalBaselineDecoder::new(
                    newest.canonical,
                ));
            }
            let Some(decoder) = self.baseline_decoder.as_mut() else {
                break;
            };
            report.steps += 1;
            match decoder.step(32) {
                Ok(cg_netproto::IncrementalBaselineProgress::Working { .. }) => {}
                Ok(cg_netproto::IncrementalBaselineProgress::Complete(baseline)) => {
                    report.completed += 1;
                    self.baselines.push_back(baseline);
                    self.transport_diagnostics.baseline_queue_max = self
                        .transport_diagnostics
                        .baseline_queue_max
                        .max(self.baselines.len());
                    while self.baselines.len() > 2 {
                        self.baselines.pop_front();
                        self.transport_diagnostics.baseline_queue_drops += 1;
                    }
                    self.baseline_decoder = None;
                }
                Err(error) => {
                    eprintln!("baseline decode: {error}");
                    self.baseline_decoder = None;
                }
            }
            let unfinished = self.baseline_decoder.is_some()
                || !self.baseline_payloads.is_empty();
            if !unfinished {
                break;
            }
            if report.steps != 0 && Instant::now() >= deadline {
                report.budget_exhausted = true;
                self.transport_diagnostics.decode_budget_exhaustions += 1;
                break;
            }
        }
        report.micros = start.elapsed().as_micros() as u64;
        report
    }

    /// Take the oldest complete baseline awaiting atomic application.
    pub(crate) fn take_baseline(&mut self) -> Option<cg_netproto::WorldBaseline> {
        self.baselines.pop_front()
    }

    /// Pop the oldest decoded world datagram. The mission runtime owns
    /// generation/order policy through `Replica` and the service budget.
    pub(crate) fn pop_delta(
        &mut self,
    ) -> Option<(cg_netproto::WorldDelta, usize, Instant)> {
        self.deltas
            .pop_front()
            .map(|queued| (queued.delta, queued.payload_len, queued.received_at))
    }

    pub(crate) fn queue_metrics(&self) -> QueueMetrics {
        let now = Instant::now();
        QueueMetrics {
            raw_len: self.udp_raw.len(),
            raw_oldest_age_us: self
                .udp_raw
                .front()
                .map(|queued| now.duration_since(queued.received_at).as_micros() as u64)
                .unwrap_or(0),
            decoded_len: self.deltas.len(),
            decoded_oldest_age_us: self
                .deltas
                .front()
                .map(|queued| now.duration_since(queued.received_at).as_micros() as u64)
                .unwrap_or(0),
            baseline_payload_len: self.baseline_payloads.len(),
            baseline_payload_oldest_age_us: self
                .baseline_payloads
                .front()
                .map(|queued| now.duration_since(queued.received_at).as_micros() as u64)
                .unwrap_or(0),
            baseline_decoder_active: self.baseline_decoder.is_some(),
            decoded_baseline_len: self.baselines.len(),
        }
    }

    /// Reassemble one baseline TCP chunk and queue canonical complete
    /// payloads for staged decode.
    pub(super) fn handle_baseline_chunk(&mut self, payload: &[u8]) {
        if let Ok(chunk) = cg_netproto::decode_baseline_chunk(payload) {
            match self.baseline_reassembler.add_chunk(&chunk) {
                Ok(Some(canonical)) => {
                    self.baseline_payloads.push_back(QueuedBaselinePayload {
                        canonical,
                        received_at: Instant::now(),
                    });
                    self.transport_diagnostics.baseline_payload_queue_max = self
                        .transport_diagnostics
                        .baseline_payload_queue_max
                        .max(self.baseline_payloads.len());
                    // TCP ordering makes the newest complete recovery
                    // payload a full replacement. Keep one spare for
                    // supersede-aware decode startup, never an
                    // unbounded backlog of stale worlds.
                    while self.baseline_payloads.len() > 2 {
                        self.baseline_payloads.pop_front();
                        self.transport_diagnostics.baseline_queue_drops += 1;
                    }
                }
                Ok(None) => {}
                Err(error) => eprintln!("baseline chunk: {error}"),
            }
        }
    }

    /// Observe an applied continuous-input frontier from the newest
    /// acknowledgement or coherent lane snapshot. A stall while inputs remain
    /// outstanding moves subsequent input onto TCP exactly once.
    fn note_uplink_frontier(&mut self, frontier: u32, now: Instant) {
        if self
            .udp_input_fallback
            .note_applied_frontier_at(frontier, now)
        {
            self.transport_diagnostics.udp_input_tcp_fallbacks += 1;
            eprintln!("input UDP uplink stalled; switching input to TCP");
        }
    }

    /// Retain the newest useful input acknowledgement frontier.
    pub(super) fn handle_input_ack(&mut self, payload: &[u8]) {
        if let Ok(ack) = cg_netproto::decode_input_ack(payload) {
            let replace = self.input_ack.map_or(true, |current| {
                ack.server_tick > current.server_tick
                    || ack.newest_input_seq_seen >= current.newest_input_seq_seen
            });
            if replace {
                self.input_ack = Some(ack);
                self.note_uplink_frontier(
                    ack.continuous_input_seq_applied,
                    Instant::now(),
                );
            }
        }
    }

    /// Latest input acknowledgement frontier, if one has arrived.
    pub fn input_ack(&self) -> Option<cg_netproto::InputAck> {
        self.input_ack
    }
}

impl NetSession {
    /// Whether the thin-client runtime should produce input and consume
    /// server state this quantum. Terminal lifecycle states stop publication
    /// but leave already received state available for debrief presentation.
    pub fn active(&self) -> bool {
        self.close_reason.is_none() && self.mission_result.is_none() && !self.lobby_reset
    }

    /// Publish one just-produced input generation immediately. The
    /// return value is the prediction sequence and exact record the caller
    /// should integrate locally for this quantum.
    ///
    /// Edge-bearing generations are emitted as two sequenced wire records:
    /// first the exactly-once edge record, then the newest continuous-only
    /// axes/levels. Server policy merges the edge fields onto that newest
    /// continuous base, so a fire pulse can neither resurrect stale stick
    /// positions nor be lost merely because a newer continuous sample passed
    /// it in UDP order. The prediction sequence is the continuous record:
    /// every presented quantum has exactly one continuous sample, while edge
    /// content is gameplay-neutral inside the shared airframe integrator.
    /// Returns the continuous prediction sequence, the continuous-only
    /// record, and — when this quantum carried edge content — the edge
    /// sequence with the original edge-bearing record. The predictor needs
    /// the edge sequence/record pair to decide at each rebase whether the
    /// snapshot's edge frontier already covers the actuator pulse.
    #[allow(clippy::type_complexity)]
    pub fn publish_input(
        &mut self,
        packed_record: [u8; 8],
    ) -> Result<Option<(u32, [u8; 8], Option<(u32, [u8; 8])>)>, String> {
        if !self.active() {
            return Ok(None);
        }
        let continuous = cg_netproto::continuous_part(packed_record);
        let mut edge_out = None;
        if cg_netproto::record_has_edge(packed_record) {
            self.edge_input_seq = self.edge_input_seq.wrapping_add(1).max(1);
            let edge_seq = self.edge_input_seq;
            self.client.send_input_with_space(
                self.epoch,
                edge_seq,
                packed_record,
                false,
            )?;
            self.unacked_edges.insert(edge_seq, packed_record);
            edge_out = Some((edge_seq, packed_record));
        }
        self.continuous_input_seq = self.continuous_input_seq.wrapping_add(1).max(1);
        let prediction_seq = self.continuous_input_seq;
        self.client.send_input_with_space(
            self.epoch,
            prediction_seq,
            continuous,
            true,
        )?;

        // Edge redundancy is acknowledgement-driven rather than blind per-frame
        // duplication. Retransmit the whole small FIFO once every six quanta;
        // normal loss is repaired within ~100 ms while normal acknowledgement
        // at LAN/Internet RTT usually removes entries before the first copy.
        if self.edge_retransmit_countdown == 0 {
            for (seq, record) in self.unacked_edges.clone() {
                self.client.send_input_with_space(
                    self.epoch,
                    seq,
                    record,
                    false,
                )?;
            }
            self.edge_retransmit_countdown = 6;
        } else {
            self.edge_retransmit_countdown -= 1;
        }
        Ok(Some((prediction_seq, continuous, edge_out)))
    }

    /// Consume world state under the interactive display-thread budget. The
    /// ingress poll has already separated cheap lifecycle/input-ack handling
    /// from world-state decode, so this method is the only place where split
    /// world bursts can consume substantial time. Raw and decoded leftovers
    /// remain queued in ingress order for later presented quanta.
    /// Budgeted interactive service for one presented frame covering
    /// `clock_quanta` fixed-time quanta. Catch-up batches still present only
    /// one pose, but the remote interpolation clock represents elapsed
    /// simulation time and therefore advances by the whole batch count.
    pub(crate) fn service_budgeted_for_quanta(
        &mut self,
        environment: &PredictionEnvironment<'_>,
        clock_quanta: u32,
    ) -> Result<ServiceReport, String> {
        self.service_impl(
            environment,
            Some(Instant::now() + SERVICE_BUDGET),
            clock_quanta,
        )
    }

    fn service_impl(
        &mut self,
        environment: &PredictionEnvironment<'_>,
        deadline: Option<Instant>,
        clock_quanta: u32,
    ) -> Result<ServiceReport, String> {
        self.harvest();
        let remote_counts_before = (
            self.replica.stats.remote_interp_quanta,
            self.replica.stats.remote_extrap_quanta,
            self.replica.stats.remote_hold_quanta,
        );
        let unlimited_deadline = || Instant::now() + Duration::from_secs(3600);
        let service_deadline = deadline.unwrap_or_else(unlimited_deadline);
        let expired = |deadline: Option<Instant>| {
            deadline.is_some_and(|deadline| Instant::now() >= deadline)
        };
        let mut report = ServiceReport {
            baseline_decode: self.client.decode_baseline_until(service_deadline),
            ..ServiceReport::default()
        };

        // Complete TCP baselines are a full replica reset. The acknowledgement
        // is sent only after the replica accepted the baseline, so the server
        // can distinguish transport completion from client application.
        // A routine baseline refresh is NOT a prediction reset: the predictor
        // keeps its outstanding input queue and continuity smoothing, and the
        // ordinary rebase path reconciles onto the baseline's coherent
        // ownship sample. Only epoch/generation/death-scale discontinuities
        // reset prediction, and those are detected inside `rebase` itself.
        let mut rebased = false;
        let baseline_apply_start = Instant::now();
        let mut baseline_apply_exhausted = false;
        while let Some(baseline) = self.client.take_baseline() {
            let baseline_id = baseline.baseline_id;
            let server_tick = baseline.server_tick;
            let epoch = baseline.epoch;
            if self.replica.apply_baseline(baseline) == ReplicaApplyOutcome::Applied {
                self.client
                    .send_baseline_ack(epoch, baseline_id, server_tick)?;
                self.last_resync_request = None;
                report.baselines_applied += 1;
                rebased = true;
                // A baseline resets the interpolation clock onto a new
                // timeline. Events scheduled against the pre-reset clock no
                // longer have a meaningful aligned release time, and playing
                // them late would voice world states the world no longer
                // shows - drop them with the reset.
                self.scheduled_events.clear();
            }
            if expired(deadline) && !self.client.baselines.is_empty() {
                baseline_apply_exhausted = true;
                break;
            }
        }
        report.baseline_apply_micros = baseline_apply_start.elapsed().as_micros() as u64;

        report.delta_decode = self.client.decode_deltas_until(service_deadline);
        let mut accepted_update = false;
        let delta_apply_start = Instant::now();
        let mut delta_apply_exhausted = false;
        while let Some((delta, payload_len, _received_at)) = self.client.pop_delta() {
            report.deltas_processed += 1;
            report.delta_bytes_applied += payload_len as u32;
            // Per-stream accounting uses frame wire size (the three-byte server
            // envelope plus the canonical world-delta payload), matching the
            // server transport-edge counters. These are ingress/transport
            // totals even when reordering or staleness later rejects the copy.
            let wire_len = payload_len as u32 + 3;
            if delta.flags & cg_netproto::WORLD_DELTA_FLAG_ORDNANCE_PRIORITY != 0 {
                report.ordnance_priority_delta_packets += 1;
                report.ordnance_priority_delta_bytes += wire_len;
            } else if delta.flags & cg_netproto::WORLD_DELTA_FLAG_LANE_PRIORITY != 0 {
                report.lane_priority_delta_packets += 1;
                report.lane_priority_delta_bytes += wire_len;
            } else {
                report.coherent_delta_packets += 1;
                report.coherent_delta_bytes += wire_len;
            }
            if delta.flags & cg_netproto::WORLD_DELTA_FLAG_CONTINUATION != 0 {
                report.continuation_delta_packets += 1;
                report.continuation_delta_bytes += wire_len;
            }
            let applied = self.replica.apply_delta(delta, payload_len)
                == ReplicaApplyOutcome::Applied;
            accepted_update |= applied;
            report.deltas_applied += u32::from(applied);
            if expired(deadline) && self.client.queue_metrics().decoded_len != 0 {
                delta_apply_exhausted = true;
                break;
            }
        }
        report.delta_apply_micros = delta_apply_start.elapsed().as_micros() as u64;
        report.accepted_update = accepted_update;
        report.budget_exhausted = report.baseline_decode.budget_exhausted
            || report.delta_decode.budget_exhausted
            || baseline_apply_exhausted
            || delta_apply_exhausted;
        if baseline_apply_exhausted || delta_apply_exhausted {
            self.client
                .transport_diagnostics
                .apply_budget_exhaustions += 1;
        }

        if let Some(ack) = self.client.input_ack() {
            // Edge pruning uses the newest frontier: edge retransmission is
            // exactly-once by sequence, so a newer ack can only shrink the
            // retransmit set correctly.
            while self
                .unacked_edges
                .first_key_value()
                .is_some_and(|(seq, _)| *seq <= ack.newest_edge_seq_applied)
            {
                let seq = *self.unacked_edges.first_key_value().map(|(seq, _)| seq).unwrap();
                self.unacked_edges.remove(&seq);
            }
        }
        if accepted_update || rebased {
            // Rebase once per presented quantum after the accepted datagram
            // batch, and only from a coherent sample: object pose, lane
            // dynamics, and both applied-input frontiers must all describe
            // the same authoritative server tick. When the exact-tick object
            // entry has not arrived (its datagram was lost), prediction is
            // retained unchanged; player objects are never suppressed and
            // heartbeats carry every lane, so the next update tick provides
            // a coherent pair. Sustained loss escalates through the replica's
            // ordinary resync path, whose recovery baseline is itself
            // coherent.
            if let Some(sample) = crate::world_view::authoritative_ownship_from_replica(
                &self.replica,
                self.local_lane as u8,
            ) {
                self.client
                    .note_uplink_frontier(sample.continuous_frontier, Instant::now());
                let pre = self.predictor.predicted_object().cloned();
                let pending_before = self.predictor.pending_input_count();
                let rebase_start = Instant::now();
                let reconciliation = self.predictor.rebase(
                    &sample.object,
                    sample.server_tick,
                    sample.continuous_frontier,
                    sample.edge_frontier,
                    environment,
                    sample.ground_seed,
                );
                report.rebase_micros = rebase_start.elapsed().as_micros() as u64;
                // Attribution trace for significant corrections. Half a
                // terrain cell (three feet at the byte-proven 0x15555 world
                // units per foot) selects pilot-visible discontinuities
                // rather than the zero-mean noise floor; every entry must be
                // classifiable from its own fields rather than correlated
                // after the fact.
                if reconciliation.correction_distance >= (1 << 18)
                    || reconciliation.correction_angle_max >= (1 << 22)
                    || reconciliation.snapped
                    || pending_before > 20
                {
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_millis())
                        .unwrap_or(0);
                    let line = format!(
                        "CORR lane={} ms={} tick={} baseline={} newest={} gen={}/{} alive={} hull={} cf={} ef={} pend={} replayed={} snapped={} dist={} ang=({},{},{}) pred=({},{},{}) auth=({},{},{}) pv=({},{},{}) av=({},{},{}) unacked_edges={} baseline_applied={} resync_pending={} seq_gaps={}",
                        self.local_lane,
                        now_ms,
                        sample.server_tick,
                        self.replica.baseline_id(),
                        self.replica.newest_server_tick(),
                        sample.object.generation,
                        pre.as_ref().map(|object| object.generation).unwrap_or(0),
                        sample.object.alive,
                        sample.object.hull,
                        sample.continuous_frontier,
                        sample.edge_frontier,
                        pending_before,
                        reconciliation.replayed_inputs,
                        u8::from(reconciliation.snapped),
                        reconciliation.correction_distance,
                        reconciliation.correction_pitch,
                        reconciliation.correction_yaw,
                        reconciliation.correction_roll,
                        pre.as_ref().map(|object| object.x).unwrap_or(0),
                        pre.as_ref().map(|object| object.z).unwrap_or(0),
                        pre.as_ref().map(|object| object.alt).unwrap_or(0),
                        sample.object.x,
                        sample.object.z,
                        sample.object.alt,
                        pre.as_ref().map(|object| object.vx).unwrap_or(0),
                        pre.as_ref().map(|object| object.vz).unwrap_or(0),
                        pre.as_ref().map(|object| object.vy).unwrap_or(0),
                        sample.object.vx,
                        sample.object.vz,
                        sample.object.vy,
                        self.unacked_edges.len(),
                        u8::from(rebased),
                        u8::from(self.replica.resync_needed().is_some()),
                        self.replica.stats.update_sequence_gaps,
                    );
                    self.correction_trace.push(line);
                }
                report.reconciliation = Some(reconciliation);
                self.last_reconcile = Some(reconciliation);
                rebased = true;
            } else {
                // Coherence skip accounting: an accepted update whose lane
                // lacks the exact-tick object entry means rebase is deferred
                // this quantum. Isolated skips are ordinary packet loss or
                // split-datagram ordering; sustained skips are evidence of a
                // projection/suppression defect.
                self.rebase_skips = self.rebase_skips.saturating_add(1);
                if self.rebase_skips % 30 == 1 {
                    let lane_tick = self
                        .replica
                        .lane(self.local_lane as u8)
                        .map(|lane| lane.server_tick)
                        .unwrap_or(0);
                    self.correction_trace.push(format!(
                        "REBASE_SKIP lane={} count={} lane_tick={} newest={}",
                        self.local_lane,
                        self.rebase_skips,
                        lane_tick,
                        self.replica.newest_server_tick(),
                    ));
                }
            }
        }
        let _ = rebased;

        if let Some(reason) = self.replica.resync_needed() {
            let now = Instant::now();
            let due = self
                .last_resync_request
                .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(1));
            if due {
                self.client.send_resync_req(
                    self.epoch,
                    self.replica.baseline_id(),
                    self.replica.highest_update_seq(),
                    reason.wire(),
                )?;
                self.replica.note_resync_requested();
                self.last_resync_request = Some(now);
                report.resync_requested = true;
            }
        }

        for event in self.replica.drain_events() {
            self.scheduled_events
                .entry(event.server_tick)
                .or_default()
                .push(event);
        }
        for _ in 0..clock_quanta.max(1) {
            self.replica.advance_interpolation_clock();
            self.predictor.decay_visual_error();
        }
        report.events = self.release_aligned_events();
        report.resync_pending = self.replica.resync_needed().is_some();
        report.queues = self.client.queue_metrics();
        report.newest_server_tick = self.replica.newest_server_tick();
        report.remote_interp_quanta = self
            .replica
            .stats
            .remote_interp_quanta
            .saturating_sub(remote_counts_before.0);
        report.remote_extrap_quanta = self
            .replica
            .stats
            .remote_extrap_quanta
            .saturating_sub(remote_counts_before.1);
        report.remote_hold_quanta = self
            .replica
            .stats
            .remote_hold_quanta
            .saturating_sub(remote_counts_before.2);
        Ok(report)
    }

    /// Release scheduled world events whose emission tick the presentation
    /// clock has reached. The interpolated visual world shows remote state
    /// `REMOTE_INTERPOLATION_DELAY_TICKS` behind the estimated current
    /// server tick, so an event emitted at tick T becomes visible in the
    /// world exactly when the clock's server-tick estimate passes
    /// `T + delay` - releasing then keeps audible events synchronized with
    /// the visual world state that produced them, and because every client
    /// slews its clock toward the same authoritative target the release
    /// moments agree across clients regardless of per-client ingress
    /// timing. Without a running clock (pre-baseline) events release
    /// immediately rather than queueing on a timeline that does not exist.
    fn release_aligned_events(&mut self) -> Vec<cg_netproto::WorldEvent> {
        const MAX_SCHEDULED_EVENT_TICKS: usize = 512;
        let due_through = match self.replica.presentation_clock_server_tick() {
            Some(clock) => clock,
            None => u64::MAX,
        };
        let mut released = Vec::new();
        while let Some((&tick, _)) = self.scheduled_events.first_key_value() {
            let aligned =
                tick.saturating_add(crate::replica::REMOTE_INTERPOLATION_DELAY_TICKS as u64)
                    <= due_through;
            let overflow = self.scheduled_events.len() > MAX_SCHEDULED_EVENT_TICKS;
            if !aligned && !overflow {
                break;
            }
            if let Some(mut events) = self.scheduled_events.remove(&tick) {
                released.append(&mut events);
            }
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::transport::{read_frame, NetImpairment, UDP_READ_PACKET_BUDGET};
    use super::super::{test_client_pair, test_start_info, NetImpairmentConfig};
    use std::net::UdpSocket;

    /// Budgeted service fairness: a synthetic burst of split world
    /// datagrams cannot be consumed in one expired-budget pass, yet every
    /// queued packet converges in ingress order over later passes. Stable
    /// event IDs remain exactly-once even when a repeated copy spans the
    /// bounded drain boundary.
    #[test]
    fn budgeted_service_drains_split_burst_fairly() {
        let (client, _server) = test_client_pair();
        let start = test_start_info();
        let mut net = NetSession::new(client, &start);
        assert_eq!(
            net.replica.apply_baseline(cg_netproto::WorldBaseline {
                codec_version: cg_netproto::CODEC_VERSION,
                epoch: start.epoch,
                baseline_id: 1,
                server_tick: 0,
                wind: cg_netproto::Wind::default(),
                objects: Vec::new(),
                lanes: Vec::new(),
                objective_lanes: [0; 64],
                mission: cg_netproto::MissionTrailer::default(),
            }),
            ReplicaApplyOutcome::Applied
        );

        let direct_height = |_x: i32, _z: i32| 0;
        let contact_height = |_x: i32, _z: i32| 0;
        let environment = PredictionEnvironment {
            direct_height: &direct_height,
            contact_height: &contact_height,
            wind_x: 0,
            wind_z: 0,
            enhanced_rockets: false,
            vehicle: cg_core::VehicleProfile::COMANCHE,
            platform: cg_core::PlayerPlatform::COMANCHE,
            ground_lock_active: false,
        };
        const PACKET_COUNT: u64 = 12;
        let repeated_event = cg_netproto::WorldEvent {
            event_id: 77,
            server_tick: 1,
            kind: cg_netproto::event_kind::POSITIONAL_SOUND,
            object: cg_netproto::ObjectRef::default(),
            x: 0,
            z: 0,
            alt: 0,
            a: 0,
            b: 0,
            payload: Vec::new(),
        };
        for index in 0..PACKET_COUNT {
            let delta = cg_netproto::WorldDelta {
                codec_version: cg_netproto::CODEC_VERSION,
                epoch: start.epoch,
                update_seq: index + 1,
                server_tick: index + 1,
                baseline_id: 1,
                flags: 0,
                objects: Vec::new(),
                lanes: Vec::new(),
                events: if index < 2 {
                    vec![repeated_event.clone()]
                } else {
                    Vec::new()
                },
                mission: cg_netproto::MissionTrailer::default(),
            };
            let payload = cg_netproto::encode_world_delta(&delta).expect("encode synthetic delta");
            net.client
                .queue_world_payload(payload, Instant::now());
        }

        // An already-expired deadline is the deterministic extreme of an
        // exhausted display-frame budget. The service contract still requires
        // one unit of forward progress per pass, never zero-progress livelock
        // and never unbounded burst consumption.
        let mut total_processed = 0u32;
        let mut event_ids = Vec::new();
        let mut passes = 0u32;
        let mut exhausted_passes = 0u32;
        loop {
            let report = net
                .service_impl(&environment, Some(Instant::now()), 1)
                .expect("budgeted service");
            total_processed += report.deltas_processed;
            event_ids.extend(report.events.iter().map(|event| event.event_id));
            exhausted_passes += u32::from(report.budget_exhausted);
            passes += 1;
            let queues = net.client.queue_metrics();
            if queues.raw_len == 0 && queues.decoded_len == 0 {
                break;
            }
            assert!(
                passes <= PACKET_COUNT as u32 + 2,
                "budgeted service made no fair forward progress: passes={passes} queues={queues:?}"
            );
        }
        assert_eq!(total_processed, PACKET_COUNT as u32);
        assert!(passes > 1, "expired budget consumed the whole burst in one pass");
        assert!(exhausted_passes > 0, "burst never reported budget exhaustion");
        assert_eq!(
            net.replica.stats.deltas_applied,
            PACKET_COUNT,
            "not every deferred datagram converged"
        );
        assert_eq!(
            event_ids.iter().filter(|id| **id == 77).count(),
            1,
            "stable event repeated across the bounded drain boundary: {event_ids:?}"
        );
        assert_eq!(net.client.transport_diagnostics.delta_queue_drops, 0);
        assert_eq!(net.client.transport_diagnostics.udp_raw_queue_drops, 0);
        assert_eq!(net.replica.stats.resync_requests, 0);
    }

    /// Stable-id events must not voice at datagram-arrival time: independent
    /// per-client ingress scheduling would then decide when a trigger voice
    /// plays, so two pilots hear the same line at audibly different moments.
    /// Release is aligned to the presentation interpolation clock instead -
    /// the shared timeline both clients slew toward the same authoritative
    /// target - so an event emitted at tick T voices only once the clock's
    /// server-tick estimate passes T plus the interpolation delay, which is
    /// also when the interpolated visual world shows the state that produced
    /// it. An event whose aligned time has already passed (late arrival)
    /// releases immediately rather than adding latency twice.
    #[test]
    fn events_release_on_presentation_clock_not_packet_arrival() {
        let (client, _server) = test_client_pair();
        let start = test_start_info();
        let mut net = NetSession::new(client, &start);
        assert_eq!(
            net.replica.apply_baseline(cg_netproto::WorldBaseline {
                codec_version: cg_netproto::CODEC_VERSION,
                epoch: start.epoch,
                baseline_id: 1,
                server_tick: 100,
                wind: cg_netproto::Wind::default(),
                objects: Vec::new(),
                lanes: Vec::new(),
                objective_lanes: [0; 64],
                mission: cg_netproto::MissionTrailer::default(),
            }),
            ReplicaApplyOutcome::Applied
        );

        let direct_height = |_x: i32, _z: i32| 0;
        let contact_height = |_x: i32, _z: i32| 0;
        let environment = PredictionEnvironment {
            direct_height: &direct_height,
            contact_height: &contact_height,
            wind_x: 0,
            wind_z: 0,
            enhanced_rockets: false,
            vehicle: cg_core::VehicleProfile::COMANCHE,
            platform: cg_core::PlayerPlatform::COMANCHE,
            ground_lock_active: false,
        };
        let event = cg_netproto::WorldEvent {
            event_id: 55,
            server_tick: 101,
            kind: cg_netproto::event_kind::TRIGGER_SOUND,
            object: cg_netproto::ObjectRef::default(),
            x: 0,
            z: 0,
            alt: 0,
            a: 0,
            b: 0,
            payload: Vec::new(),
        };
        let delta = cg_netproto::WorldDelta {
            codec_version: cg_netproto::CODEC_VERSION,
            epoch: start.epoch,
            update_seq: 1,
            server_tick: 101,
            baseline_id: 1,
            flags: 0,
            objects: Vec::new(),
            lanes: Vec::new(),
            events: vec![event],
            mission: cg_netproto::MissionTrailer::default(),
        };
        net.client.queue_world_payload(
            cg_netproto::encode_world_delta(&delta).expect("encode delta"),
            Instant::now(),
        );

        // The baseline parks the interpolation clock at tick 88; the event's
        // aligned release is clock tick 101, i.e. a presentation-clock
        // server-tick estimate of 113. The first service pass applies the
        // datagram but must not voice the event yet - under arrival-time
        // playback it would have.
        let first = net
            .service_impl(&environment, None, 1)
            .expect("first service pass");
        assert!(
            first.events.iter().all(|event| event.event_id != 55),
            "event voiced at packet-arrival time instead of clock-aligned time"
        );

        let mut released_on_pass = None;
        let mut passes = 1u64;
        while released_on_pass.is_none() {
            passes += 1;
            let report = net
                .service_impl(&environment, None, 1)
                .expect("service pass");
            if report.events.iter().any(|event| event.event_id == 55) {
                released_on_pass = Some(passes);
                assert_eq!(
                    report.events.iter().filter(|event| event.event_id == 55).count(),
                    1,
                    "aligned event voiced more than once"
                );
            }
            assert!(passes < 200, "event never released: clock stalled?");
        }
        // Release must happen only once the presentation clock's server-tick
        // estimate has reached the event tick plus the interpolation delay.
        let released = released_on_pass.unwrap();
        assert!(
            released >= 12,
            "event released before its aligned clock time: pass {released}"
        );
        // Nothing may linger in the schedule afterwards.
        assert!(net.scheduled_events.is_empty());
        // Later passes must not replay it.
        let report = net
            .service_impl(&environment, None, 1)
            .expect("post-release pass");
        assert!(report.events.iter().all(|event| event.event_id != 55));
    }

    /// Overflow is allowed to sacrifice obsolete transform-only datagrams,
    /// never simply the oldest packet regardless of payload class. The fixed
    /// world-delta header lets the raw queue make that distinction without
    /// decoding object entries on the display thread.
    #[test]
    fn world_queue_overflow_preserves_event_carriers() {
        let (mut client, _server) = test_client_pair();
        let start = test_start_info();
        let event = cg_netproto::WorldEvent {
            event_id: 91,
            server_tick: 1,
            kind: cg_netproto::event_kind::POSITIONAL_SOUND,
            object: cg_netproto::ObjectRef::default(),
            x: 0,
            z: 0,
            alt: 0,
            a: 0,
            b: 0,
            payload: Vec::new(),
        };
        let make_payload = |update_seq: u64, events: Vec<cg_netproto::WorldEvent>| {
            cg_netproto::encode_world_delta(&cg_netproto::WorldDelta {
                codec_version: cg_netproto::CODEC_VERSION,
                epoch: start.epoch,
                update_seq,
                server_tick: update_seq,
                baseline_id: 1,
                flags: 0,
                objects: Vec::new(),
                lanes: Vec::new(),
                events,
                mission: cg_netproto::MissionTrailer::default(),
            })
            .expect("encode overflow-test delta")
        };
        client.queue_world_payload(make_payload(1, vec![event]), Instant::now());
        for update_seq in 2..=(UDP_RAW_QUEUE_CAP as u64 + 8) {
            client.queue_world_payload(make_payload(update_seq, Vec::new()), Instant::now());
        }
        assert_eq!(client.udp_raw.len(), UDP_RAW_QUEUE_CAP);
        assert!(
            client
                .udp_raw
                .iter()
                .any(|frame| cg_netproto::world_delta_header_event_count(&frame.payload) == Some(1)),
            "overflow discarded the event carrier instead of transform-only traffic"
        );
        assert!(client.transport_diagnostics.udp_raw_queue_drops > 0);
        assert_eq!(client.transport_diagnostics.world_event_packet_drops, 0);

        // The decoded queue applies the same victim selection after wire
        // decode. Decoding the retained raw backlog must therefore keep the
        // same event carrier even though the decoded cap is much shallower.
        let report = client.decode_deltas_until(Instant::now() + Duration::from_secs(1));
        assert!(report.packets > 0);
        assert_eq!(client.deltas.len(), DECODED_DELTA_QUEUE_CAP);
        assert!(
            client.deltas.iter().any(|queued| !queued.delta.events.is_empty()),
            "decoded-queue overflow discarded the event carrier instead of transform-only traffic"
        );
        assert!(client.transport_diagnostics.delta_queue_drops > 0);
        assert_eq!(client.transport_diagnostics.world_event_packet_drops, 0);
    }

    /// Kernel ingress is likewise bounded but not lossy: one display-frame
    /// poll reads at most the packet budget, leaves the remainder in
    /// the OS queue, and the next presented-frame poll drains it fairly.
    #[test]
    fn udp_ingress_budget_drains_kernel_backlog_fairly() {
        let (mut client, _server) = test_client_pair();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let client_addr = socket.local_addr().unwrap();
        client.udp = Some((socket, "127.0.0.1:9".parse().unwrap()));
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        // Wire framing is u16 payload length, frame type, then payload. The
        // payload bytes are irrelevant to ingress accounting because world
        // world decode is deliberately deferred out of this hot path.
        let datagram = [1, 0, ty::WORLD_DELTA, 0];
        for _ in 0..(UDP_READ_PACKET_BUDGET + 8) {
            sender.send_to(&datagram, client_addr).unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));

        let first = client.drain_udp();
        assert_eq!(first.udp_packets as usize, UDP_READ_PACKET_BUDGET);
        assert!(first.udp_read_budget_exhausted);
        assert_eq!(client.udp_raw.len(), UDP_READ_PACKET_BUDGET);
        let second = client.drain_udp();
        assert_eq!(second.udp_packets, 8);
        assert!(!second.udp_read_budget_exhausted);
        assert_eq!(client.udp_raw.len(), UDP_READ_PACKET_BUDGET + 8);
    }

    /// Impairment latency emulates network transit, not client backlog. A
    /// datagram's queue age therefore starts when the impairment layer
    /// releases it into the client-visible ingress stream, not when the test
    /// kernel socket first received it.
    #[test]
    fn impairment_delay_does_not_count_as_queue_backlog_age() {
        let (mut client, _server) = test_client_pair();
        client.impairment = NetImpairment::from_config(NetImpairmentConfig {
            delay_ms: 25,
            jitter_ms: 0,
            loss_pct: 0,
        });
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let client_addr = socket.local_addr().unwrap();
        client.udp = Some((socket, "127.0.0.1:9".parse().unwrap()));
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender
            .send_to(&[1, 0, ty::WORLD_DELTA, 0], client_addr)
            .unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let _ = client.drain_udp();
        assert_eq!(client.udp_raw.len(), 0, "impaired packet released before its latency");

        std::thread::sleep(Duration::from_millis(30));
        let _ = client.drain_udp();
        assert_eq!(client.udp_raw.len(), 1);
        let age = client.queue_metrics().raw_oldest_age_us;
        assert!(
            age < 20_000,
            "impairment network transit was misreported as {age} us of client queue backlog"
        );
    }

    /// UDP uplink blackhole with a healthy downlink: acknowledgements keep
    /// arriving but the applied continuous frontier stays behind the newest
    /// sent input. After the bounded stall interval, later inputs use the
    /// already-supported TCP path with their original sequence numbers.
    #[test]
    fn stalled_udp_uplink_falls_back_to_tcp_without_resequencing() {
        let (mut client, mut server_stream) = test_client_pair();
        let client_udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let udp_downlink = UdpSocket::bind("127.0.0.1:0").unwrap();
        udp_downlink
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        client.udp = Some((client_udp, udp_downlink.local_addr().unwrap()));

        let record = [0; 8];
        client.send_input(9, 1, record).unwrap();
        client.send_input(9, 2, record).unwrap();
        let mut udp_seqs = Vec::new();
        for _ in 0..2 {
            let mut datagram = [0u8; 2048];
            let (len, _) = udp_downlink.recv_from(&mut datagram).unwrap();
            let datagram = &datagram[..len];
            let payload_len = u16::from_le_bytes([datagram[0], datagram[1]]) as usize;
            assert_eq!(datagram[2], ty::INPUT);
            let input = cg_netproto::decode_input(&datagram[3..3 + payload_len])
                .expect("decode UDP input");
            udp_seqs.push(input.input_seq);
        }
        assert_eq!(udp_seqs, [1, 2]);
        udp_downlink.set_nonblocking(true).unwrap();

        let ack = |server_tick: u64| {
            cg_netproto::encode_input_ack(&cg_netproto::InputAck {
                codec_version: cg_netproto::CODEC_VERSION,
                epoch: 9,
                server_tick,
                newest_input_seq_seen: 2,
                newest_edge_seq_applied: 0,
                continuous_input_seq_applied: 0,
                dropped_invalid_inputs: 0,
            })
        };
        client.handle_input_ack(&ack(1));
        client.handle_input_ack(&ack(2));
        assert!(!client.udp_input_fallback.tcp_fallback());
        client
            .udp_input_fallback
            .stall_started
            .replace(Instant::now() - UDP_INPUT_STALL - Duration::from_millis(1));
        client.handle_input_ack(&ack(3));
        assert!(client.udp_input_fallback.tcp_fallback());
        assert_eq!(client.transport_diagnostics.udp_input_tcp_fallbacks, 1);

        for expected_seq in 3..=4 {
            client.send_input(9, expected_seq, record).unwrap();
            let frame = read_frame(&mut server_stream)
                .unwrap()
                .expect("TCP fallback must carry input");
            assert_eq!(frame.ty, ty::INPUT);
            let input = cg_netproto::decode_input(&frame.payload)
                .expect("decode TCP input");
            assert_eq!(input.epoch, 9);
            assert_eq!(input.input_seq, expected_seq);
        }
        let mut datagram = [0u8; 64];
        assert!(
            matches!(udp_downlink.recv_from(&mut datagram), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "post-fallback inputs must not continue onto the blackholed UDP uplink"
        );
    }
}
