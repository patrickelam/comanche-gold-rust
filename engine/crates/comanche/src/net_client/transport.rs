//! Framed TCP/UDP transport primitives and impairment support for the network client.

use super::{NetClient, NetEvent};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;
use web_time::Instant;

pub const PROTO_VERSION: u8 = cg_netproto::PROTO_VERSION;
pub(super) const MAX_FRAME: usize = 1 << 20;
/// Reads stall longer than this are treated as a dead peer/lobby.
pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// TCP connect cap - the OS default can block for tens of seconds on an
/// unreachable host, which is unacceptable on an interactive menu path.
pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Datagram buffer cap - hot-path frames are tens of bytes.
pub(super) const UDP_DATAGRAM_CAP: usize = 2048;
/// Maximum kernel UDP datagrams moved into client queues by one display-thread
/// poll. A large split world burst is deliberately not drained in one syscall
/// run: the kernel queue remains bounded by the enlarged socket buffer, while
/// leftover datagrams are read fairly on subsequent presented frames.
pub(super) const UDP_READ_PACKET_BUDGET: usize = 32;

/// UDP_BIND refresh cadence. The bind datagram is the client's only proof
/// of its UDP address - a single lost copy leaves the server unable to
/// route input and world datagrams to the right endpoint. Resent for the
/// life of the session: `bind_udp` is idempotent, so repeats are safe and
/// also heal NAT address changes.
pub(super) const UDP_BIND_RETRY: Duration = Duration::from_millis(1000);

/// Explicit debug network-impairment settings for local playtesting.
/// Transport-layer only (never touches sim state or digests): `delay_ms`
/// adds fixed one-way latency, `jitter_ms` adds a uniform 0..N ms per
/// datagram, and `loss_pct` drops that percent of datagrams. Applied to
/// the UDP hot path in both directions; TCP lifecycle traffic is never
/// impaired.
#[derive(Clone, Copy, Default)]
pub(crate) struct NetImpairmentConfig {
    pub delay_ms: u64,
    pub jitter_ms: u64,
    pub loss_pct: u8,
}

#[derive(Clone, Copy, Default)]
pub(super) struct NetImpairment {
    pub(super) delay: Duration,
    pub(super) jitter: Duration,
    pub(super) loss_pct: u8,
    /// xorshift64* state for the impairment dice.
    rng: u64,
}

impl NetImpairment {
    pub(super) fn from_config(config: NetImpairmentConfig) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Self {
            delay: Duration::from_millis(config.delay_ms),
            jitter: Duration::from_millis(config.jitter_ms),
            loss_pct: config.loss_pct.min(100),
            rng: (nanos ^ u64::from(std::process::id()) << 32) | 1,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.loss_pct > 0 || !self.delay.is_zero() || !self.jitter.is_zero()
    }

    fn next_u64(&mut self) -> u64 {
        let mut state = self.rng;
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        self.rng = state;
        state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Independent per-datagram drop roll.
    pub(super) fn drops(&mut self) -> bool {
        self.loss_pct > 0 && self.next_u64() % 100 < u64::from(self.loss_pct)
    }

    /// This datagram's added latency: fixed delay plus a uniform
    /// 0..jitter draw.
    pub(super) fn latency(&mut self) -> Duration {
        if self.jitter.is_zero() {
            return self.delay;
        }
        self.delay
            + self
                .jitter
                .mul_f64(self.next_u64() as f64 / u64::MAX as f64)
    }
}

/// Wire message types (proto.rs `ty`).
pub mod ty {
    pub const JOIN: u8 = 1;
    pub const JOIN_ACCEPT: u8 = 2;
    pub const JOIN_REJECT: u8 = 3;
    pub const MISSION_REQUEST: u8 = 4;
    pub const MISSION_CHUNK: u8 = 5;
    pub const MISSION_DONE: u8 = 6;
    pub const READY: u8 = 7;
    pub const START_REQUEST: u8 = 8;
    pub const START: u8 = 9;
    pub const CHAT: u8 = 18;
    pub const EXIT: u8 = 19;
    pub const LOBBY_STATE: u8 = 22;
    pub const KICKED: u8 = 23;
    pub const PEER_LEFT: u8 = 24;
    pub const LOBBY_LIST_REQ: u8 = 25;
    pub const LOBBY_LIST: u8 = 26;
    /// S→C JSON `{tick, state}` - the server-decided mission outcome,
    /// broadcast before the lobby resets to `waiting` with the roster
    /// preserved for a rematch.
    pub const MISSION_RESULT: u8 = 28;
    /// C→S JSON `{mission_sha256, error?}` - terminal acknowledgement for
    /// one mission-bundle transfer, successful or visibly failed.
    pub const MISSION_ACK: u8 = 29;
    /// C→S JSON loadout stores selected in the waiting lobby.
    pub const LOADOUT: u8 = 30;
    /// C→S JSON `{name}` display-name edit in the waiting lobby.
    pub const RENAME: u8 = 31;
    /// S→C JSON `{scheme,password_salt,nonce,join_sha256}` - password-proof
    /// challenge for protected lobbies.
    pub const JOIN_CHALLENGE: u8 = 33;
    /// C→S JSON `{response}` - nonce-bound password proof.
    pub const JOIN_AUTH: u8 = 34;
    /// C→S empty - the sender unwound from the mission to its menu/lobby
    /// shell. When every seated player has exited, the server resets the
    /// running lobby to waiting rather than simulating an empty world.
    pub const MISSION_EXIT: u8 = 35;
    /// C→S JSON `{aircraft}` aircraft selection in the waiting lobby.
    pub const AIRCRAFT: u8 = 36;
    pub const CLOSE: u8 = 127;
    /// C→S over UDP only - `u32 lobby_id | u8 slot | u64 token`, the
    /// first datagram binding this address to the joined slot.
    pub const UDP_BIND: u8 = 32;
    /// C→S sequenced input (cg-netproto `Input`).
    pub const INPUT: u8 = 64;
    /// S→C input acknowledgement frontier.
    pub const INPUT_ACK: u8 = 65;
    /// S→C one TCP chunk of a canonical world baseline.
    pub const BASELINE_CHUNK: u8 = 66;
    /// C→S acknowledgement that a complete baseline was applied.
    pub const BASELINE_ACK: u8 = 67;
    /// S→C bounded complete-entry world update datagram.
    pub const WORLD_DELTA: u8 = 68;
    /// C→S request for a fresh baseline after loss/lifecycle recovery.
    pub const RESYNC_REQ: u8 = 69;
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub ty: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    pub(super) fn json(ty: u8, value: serde_json::Value) -> Frame {
        Frame {
            ty,
            payload: serde_json::to_vec(&value).unwrap_or_default(),
        }
    }
}

pub(super) fn read_exact_timeout(
    stream: &mut TcpStream,
    buffer: &mut [u8],
) -> Result<bool, String> {
    match stream.read_exact(buffer) {
        Ok(()) => Ok(true),
        // EOF before/inside a frame is a clean server close.
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error)
            if error.kind() == std::io::ErrorKind::WouldBlock
                || error.kind() == std::io::ErrorKind::TimedOut =>
        {
            Err("peer stalled: no data for 30s".to_string())
        }
        Err(error) => Err(format!("socket read: {error}")),
    }
}

pub(super) fn read_frame(stream: &mut TcpStream) -> Result<Option<Frame>, String> {
    let mut hdr = [0u8; 3];
    if !read_exact_timeout(stream, &mut hdr)? {
        return Ok(None);
    }
    let payload_len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
    if payload_len > MAX_FRAME {
        return Err("frame too large".to_string());
    }
    let mut payload = vec![0u8; payload_len];
    if !read_exact_timeout(stream, &mut payload)? {
        return Err("socket closed mid-payload".to_string());
    }
    Ok(Some(Frame {
        ty: hdr[2],
        payload,
    }))
}

/// Outcome of a non-consuming frame poll.
pub(super) enum PollRead {
    Frame(Frame),
    /// The short read slice elapsed with no complete frame.
    Timeout,
    /// Clean EOF before a frame.
    Eof,
}

/// Peek-based frame read for nonblocking mission network service. Mirrors
/// `poll_start`: the socket only yields complete frames, so a partial TCP
/// segment can never strand the stream mid-frame, and a `Timeout` result
/// leaves the caller free to drain UDP datagrams before retrying.
pub(super) fn read_frame_poll(stream: &mut TcpStream) -> Result<PollRead, String> {
    let mut hdr = [0u8; 3];
    loop {
        match stream.peek(&mut hdr) {
            Ok(0) => return Ok(PollRead::Eof),
            Ok(available) if available >= hdr.len() => break,
            Ok(_) => return Ok(PollRead::Timeout),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Ok(PollRead::Timeout)
            }
            Err(error) => return Err(format!("socket peek: {error}")),
        }
    }
    let payload_len = u16::from_le_bytes([hdr[0], hdr[1]]) as usize;
    if payload_len > MAX_FRAME {
        return Err("frame too large".to_string());
    }
    let mut bytes = vec![0u8; 3 + payload_len];
    loop {
        match stream.peek(&mut bytes) {
            Ok(available) if available >= bytes.len() => break,
            Ok(0) => return Ok(PollRead::Eof),
            Ok(_) => return Ok(PollRead::Timeout),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Ok(PollRead::Timeout)
            }
            Err(error) => return Err(format!("socket peek: {error}")),
        }
    }
    stream
        .read_exact(&mut bytes)
        .map_err(|error| format!("socket read: {error}"))?;
    Ok(PollRead::Frame(Frame {
        ty: bytes[2],
        payload: bytes[3..].to_vec(),
    }))
}

pub(super) fn encode_frame(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(3 + frame.payload.len());
    out.extend_from_slice(&(frame.payload.len() as u16).to_le_bytes());
    out.push(frame.ty);
    out.extend_from_slice(&frame.payload);
    out
}

pub(super) fn write_frame(stream: &mut TcpStream, frame: &Frame) -> Result<(), String> {
    stream
        .write_all(&encode_frame(frame))
        .map_err(|error| format!("socket write: {error}"))
}

/// Bounded transport/queue diagnostics. These counters describe presentation
/// and network freshness only; simulation and protocol decisions never read
/// them.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TransportDiagnostics {
    pub(crate) delta_queue_max: usize,
    pub(crate) delta_queue_drops: u64,
    pub(crate) udp_raw_queue_max: usize,
    pub(crate) udp_raw_queue_drops: u64,
    pub(crate) world_event_packet_drops: u64,
    pub(crate) udp_read_budget_exhaustions: u64,
    pub(crate) decode_budget_exhaustions: u64,
    pub(crate) apply_budget_exhaustions: u64,
    pub(crate) baseline_queue_max: usize,
    pub(crate) baseline_queue_drops: u64,
    pub(crate) baseline_payload_queue_max: usize,
    pub(crate) udp_input_tcp_fallbacks: u64,
    pub(crate) udp_tx_delay_max: usize,
    pub(crate) udp_rx_delay_max: usize,
}

/// Nonblocking ingress work accounted by one `poll_network_report` call.
/// UDP packet/byte counts are kernel datagrams read in that call; a world
/// datagram counted here is ingress only. Its decode/apply cost is
/// reported separately by the bounded service pass.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NetworkPollReport {
    pub(crate) udp_packets: u32,
    pub(crate) udp_bytes: u32,
    pub(crate) udp_world_deferred: u32,
    pub(crate) udp_world_bytes: u32,
    pub(crate) udp_input_ack_packets: u32,
    pub(crate) udp_input_ack_bytes: u32,
    pub(crate) udp_read_budget_exhausted: bool,
    pub(crate) udp_micros: u64,
    pub(crate) tcp_frames: u32,
    pub(crate) tcp_bytes: u32,
    pub(crate) tcp_micros: u64,
}

impl NetClient {
    /// Drain every immediately available inbound frame without blocking the
    /// caller. UDP is already nonblocking; TCP is switched into nonblocking
    /// mode only for this poll and restored before returning. The peek-based
    /// frame reader never consumes a partial frame, so later polls remain
    /// frame-aligned. Lifecycle frames are dispatched into `events` here;
    /// `NetSession::poll_network` owns harvesting them into session state.
    pub fn poll_network(&mut self) -> Result<(), String> {
        self.poll_network_report().map(|_| ())
    }

    /// Nonblocking ingress poll with per-transport accounting. World
    /// datagrams are only framed and queued here; their decode/application
    /// belongs to the bounded service pass so this method stays inexpensive
    /// even when a split update burst is waiting.
    pub(crate) fn poll_network_report(&mut self) -> Result<NetworkPollReport, String> {
        let udp_start = Instant::now();
        let mut report = self.drain_udp();
        report.udp_micros = udp_start.elapsed().as_micros() as u64;
        let tcp_start = Instant::now();
        // Bound the per-call drain so a hostile or malformed peer cannot
        // keep the render quantum inside this loop forever. Hot-path
        // traffic normally rides UDP; TCP fallback frames therefore still
        // drain at wire speed without imposing a read timeout on the shell.
        for _ in 0..64 {
            if let Some(frame) = self.backlog.pop_front() {
                report.tcp_frames += 1;
                report.tcp_bytes += frame.payload.len() as u32;
                self.dispatch(frame.ty, frame.payload);
                continue;
            }
            if self.eof {
                return Err("server closed mid-mission".to_string());
            }
            self.stream
                .set_nonblocking(true)
                .map_err(|error| format!("socket nonblocking: {error}"))?;
            let polled = read_frame_poll(&mut self.stream);
            let restore = self.stream.set_nonblocking(false);
            if let Err(error) = restore {
                return Err(format!("socket blocking restore: {error}"));
            }
            match polled? {
                PollRead::Frame(frame) => {
                    report.tcp_frames += 1;
                    report.tcp_bytes += frame.payload.len() as u32;
                    self.dispatch(frame.ty, frame.payload);
                }
                PollRead::Timeout => break,
                PollRead::Eof => {
                    self.eof = true;
                    return Err("server closed mid-mission".to_string());
                }
            }
        }
        report.tcp_micros = tcp_start.elapsed().as_micros() as u64;
        Ok(report)
    }

    /// Move every queued UDP datagram through `dispatch`. Each datagram
    /// is one complete frame; malformed or oversized payloads drop.
    /// Debug impairment holds outbound datagrams and inbound frames in
    /// latency queues serviced by the once-per-quantum ingress poll.
    pub(super) fn drain_udp(&mut self) -> NetworkPollReport {
        let mut report = NetworkPollReport::default();
        // Refresh UDP_BIND on cadence for the session's life: the first
        // copy can be lost on a real internet path, which would leave
        // uploads unroutable until recovery traffic re-establishes the
        // address. Repeats are idempotent server-side and also re-assert
        // the binding after NAT address changes.
        if let Some((bytes, target, last)) = &mut self.udp_bind_refresh {
            if last.elapsed() >= UDP_BIND_RETRY {
                if let Some((sock, _)) = &self.udp {
                    let _ = sock.send_to(bytes, *target);
                }
                *last = Instant::now();
            }
        }
        let now = Instant::now();
        // Scan the whole queue: staggered FEC copies and impairment jitter
        // append entries whose release times are not monotonic, so a
        // front-only drain could strand an earlier copy behind a later one.
        let mut drain_index = 0;
        while drain_index < self.udp_tx_delay.len() {
            if self.udp_tx_delay[drain_index].0 <= now {
                let (_, bytes) = self.udp_tx_delay.remove(drain_index).unwrap();
                if let Some((sock, target)) = &self.udp {
                    let _ = sock.send_to(&bytes, *target);
                }
            } else {
                drain_index += 1;
            }
        }
        let Some((sock, _)) = &self.udp else {
            return report;
        };
        let mut datagram = [0u8; UDP_DATAGRAM_CAP];
        let mut frames: Vec<(Frame, Instant)> = Vec::new();
        // The display-thread ingress budget keeps a split world-update burst
        // from becoming unbounded socket-drain work. The kernel queue remains
        // bounded by the enlarged socket buffer and leftovers drain fairly on
        // subsequent presented frames.
        let read_packet_budget = UDP_READ_PACKET_BUDGET;
        for _ in 0..read_packet_budget {
            match sock.recv_from(&mut datagram) {
                Ok((bytes_read, _)) => {
                    report.udp_packets += 1;
                    report.udp_bytes += bytes_read as u32;
                    if bytes_read < 3 {
                        continue;
                    }
                    let payload_len = u16::from_le_bytes([datagram[0], datagram[1]]) as usize;
                    if payload_len + 3 <= bytes_read && payload_len <= UDP_DATAGRAM_CAP - 3 {
                        let frame = Frame {
                            ty: datagram[2],
                            payload: datagram[3..3 + payload_len].to_vec(),
                        };
                        let received_at = Instant::now();
                        if self.impairment.drops() {
                            continue;
                        }
                        let latency = self.impairment.latency();
                        if latency.is_zero() {
                            frames.push((frame, received_at));
                        } else {
                            self.udp_rx_delay
                                .push_back((Instant::now() + latency, frame));
                            self.transport_diagnostics.udp_rx_delay_max = self
                                .transport_diagnostics
                                .udp_rx_delay_max
                                .max(self.udp_rx_delay.len());
                        }
                    }
                }
                Err(_) => break,
            }
        }
        if report.udp_packets as usize >= read_packet_budget {
            // `peek` distinguishes "exactly budget-sized" from a genuine
            // kernel backlog without consuming a thirty-third datagram. The
            // probe buffer must fit a whole datagram: Windows reports
            // WSAEMSGSIZE rather than a successful truncated peek when it is
            // smaller than the queued packet.
            let mut probe = [0u8; UDP_DATAGRAM_CAP];
            if sock.peek(&mut probe).is_ok() {
                report.udp_read_budget_exhausted = true;
                self.transport_diagnostics.udp_read_budget_exhaustions += 1;
            }
        }
        // Release impairment-held inbound frames whose latency elapsed.
        // They append after freshly received frames - reordering under
        // jitter is the point of the debug profile.
        while let Some((release, _)) = self.udp_rx_delay.front() {
            if *release > now {
                break;
            }
            let (_, frame) = self.udp_rx_delay.pop_front().unwrap();
            frames.push((frame, Instant::now()));
        }
        for (frame, received_at) in frames {
            let wire_bytes = frame.payload.len() as u32 + 3;
            if frame.ty == ty::WORLD_DELTA {
                report.udp_world_deferred += 1;
                report.udp_world_bytes += wire_bytes;
                self.queue_world_payload(frame.payload, received_at);
            } else {
                if frame.ty == ty::INPUT_ACK {
                    report.udp_input_ack_packets += 1;
                    report.udp_input_ack_bytes += wire_bytes;
                }
                self.dispatch(frame.ty, frame.payload);
            }
        }
        report
    }

    /// Route one inbound frame into mission-sync state, world queues, or
    /// lifecycle events (or the start-phase backlog).
    pub(super) fn dispatch(&mut self, frame_ty: u8, payload: Vec<u8>) {
        match frame_ty {
            ty::MISSION_CHUNK => self.handle_mission_chunk(&payload),
            ty::MISSION_DONE => self.handle_mission_done(&payload),
            ty::BASELINE_CHUNK => self.handle_baseline_chunk(&payload),
            ty::WORLD_DELTA => {
                // UDP frames normally enter this queue directly in
                // `drain_udp`; TCP fallback frames arrive here. Either way,
                // decode is deferred into the same budgeted service
                // pass so transport ingress cannot multiply display work.
                self.queue_world_payload(payload, Instant::now());
            }
            ty::INPUT_ACK => self.handle_input_ack(&payload),
            ty::PEER_LEFT => {
                if let Some(&slot) = payload.first() {
                    self.events.push(NetEvent::PeerLeft { slot });
                }
            }
            ty::KICKED => {
                if let Some(&slot) = payload.first() {
                    self.events.push(NetEvent::Kicked(slot));
                }
            }
            ty::CHAT => {
                if !payload.is_empty() {
                    self.events.push(NetEvent::Chat {
                        slot: payload[0],
                        text: String::from_utf8_lossy(&payload[1..]).to_string(),
                    });
                }
            }
            ty::EXIT => {
                if let Some(&slot) = payload.first() {
                    self.events.push(NetEvent::PeerLeft { slot });
                }
            }
            ty::LOBBY_STATE => {
                let json: serde_json::Value = serde_json::from_slice(&payload).unwrap_or_default();
                self.note_lobby_state(&json);
                self.events.push(NetEvent::LobbyState(json));
            }
            ty::MISSION_RESULT => {
                let json: serde_json::Value = serde_json::from_slice(&payload).unwrap_or_default();
                self.events.push(NetEvent::MissionResult {
                    tick: json["tick"].as_u64().unwrap_or(0) as u32,
                    state: json["state"].as_i64().unwrap_or(0) as i32,
                });
            }
            ty::CLOSE => {
                let json: serde_json::Value = serde_json::from_slice(&payload).unwrap_or_default();
                let message = json["message"].as_str().unwrap_or("closed").to_string();
                self.events.push(NetEvent::Close(message));
            }
            _ => {}
        }
    }
}
