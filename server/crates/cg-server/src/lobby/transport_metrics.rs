use crate::game_epoch::{ClientTransportStats, WorldStreamStats};
use crate::proto::{Frame, ty};
use std::time::Instant;

#[derive(Default)]
pub(super) struct ClientTransportMeter {
    pub(super) stats: ClientTransportStats,
    window_started: Option<Instant>,
    window_udp_packets: u64,
    window_udp_bytes: u64,
    window_tcp_bytes: u64,
}

pub(super) fn note_stream_burst(stream: &mut WorldStreamStats, burst: &WorldStreamStats) {
    stream.max_burst_packets = stream.max_burst_packets.max(burst.packets);
    stream.max_burst_bytes = stream.max_burst_bytes.max(burst.bytes);
}

impl ClientTransportMeter {
    pub(super) fn new(slot: u8) -> Self {
        let mut meter = Self::default();
        meter.stats.slot = slot;
        meter.window_started = Some(Instant::now());
        meter
    }

    fn world_stream_mut(&mut self, flags: u8) -> &mut WorldStreamStats {
        if flags & cg_netproto::WORLD_DELTA_FLAG_ORDNANCE_PRIORITY != 0 {
            &mut self.stats.ordnance_priority_updates
        } else if flags & cg_netproto::WORLD_DELTA_FLAG_LANE_PRIORITY != 0 {
            &mut self.stats.lane_priority_updates
        } else {
            &mut self.stats.coherent_updates
        }
    }

    fn note_frame_kind(&mut self, frame: &Frame, wire_bytes: usize) {
        match frame.ty {
            ty::WORLD_DELTA => {
                let flags = cg_netproto::world_delta_header_flags(&frame.payload).unwrap_or(0);
                let event_copies = cg_netproto::world_delta_header_event_count(&frame.payload).unwrap_or(0) as u64;
                let event_bytes = if event_copies != 0 {
                    cg_netproto::decode_world_delta(&frame.payload)
                        .map(|delta| delta.events.iter().map(cg_netproto::event_encoded_len).sum::<usize>() as u64)
                        .unwrap_or(0)
                } else {
                    0
                };
                let stream = self.world_stream_mut(flags);
                stream.packets += 1;
                stream.bytes += wire_bytes as u64;
                stream.event_copies += event_copies;
                stream.event_bytes += event_bytes;
                if flags & cg_netproto::WORLD_DELTA_FLAG_CONTINUATION != 0 {
                    stream.continuation_packets += 1;
                    stream.continuation_bytes += wire_bytes as u64;
                }
            }
            ty::INPUT_ACK => {
                self.stats.input_ack_packets += 1;
                self.stats.input_ack_bytes += wire_bytes as u64;
            }
            ty::BASELINE_CHUNK => {
                self.stats.baseline_chunks += 1;
                self.stats.baseline_bytes += wire_bytes as u64;
            }
            _ => {}
        }
    }

    pub(super) fn note_udp_frame(&mut self, frame: &Frame, wire_bytes: usize) {
        self.stats.udp_packets += 1;
        self.stats.udp_bytes += wire_bytes as u64;
        self.window_udp_packets += 1;
        self.window_udp_bytes += wire_bytes as u64;
        self.note_frame_kind(frame, wire_bytes);
    }

    pub(super) fn note_tcp_frame(&mut self, frame: &Frame, wire_bytes: usize, queue_depth: usize) {
        self.stats.tcp_frames += 1;
        self.stats.tcp_bytes += wire_bytes as u64;
        self.window_tcp_bytes += wire_bytes as u64;
        self.stats.current_tcp_queue_depth = queue_depth;
        self.stats.max_tcp_queue_depth = self.stats.max_tcp_queue_depth.max(queue_depth);
        self.note_frame_kind(frame, wire_bytes);
    }

    pub(super) fn snapshot_rates(&mut self) -> ClientTransportStats {
        let now = Instant::now();
        let seconds = self
            .window_started
            .map(|started| (now - started).as_secs_f64())
            .unwrap_or(0.0)
            .max(0.001);
        self.stats.window_seconds = seconds;
        self.stats.udp_packets_per_second = self.window_udp_packets as f64 / seconds;
        self.stats.udp_bytes_per_second = self.window_udp_bytes as f64 / seconds;
        self.stats.tcp_bytes_per_second = self.window_tcp_bytes as f64 / seconds;
        self.window_started = Some(now);
        self.window_udp_packets = 0;
        self.window_udp_bytes = 0;
        self.window_tcp_bytes = 0;
        self.stats.clone()
    }
}
