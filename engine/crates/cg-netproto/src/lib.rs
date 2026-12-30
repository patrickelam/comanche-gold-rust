//! Shared multiplayer wire types and deterministic binary codecs.
//!
//! This crate is deliberately transport-independent: it knows nothing about
//! sockets, threads, tokio, or wall-clock time. The server and client share
//! these little-endian wire representations; every decoder is explicit-length
//! checked and returns [`WireError`] instead of panicking on malformed input.
//!
//! World-state frame payloads use the frame-type assignment in
//! `docs/specs/modern-multiplayer.md`. The world-delta payload layout after
//! the fixed header is canonicalized here as:
//!
//! ```text
//! object_count × ObjectState
//! lane_count   × LaneState
//! event_count  × WorldEvent
//! MissionTrailer
//! ```
//!
//! Entries are complete quantized states, never patches against earlier
//! datagrams. `WorldBaseline` is the payload reassembled from one or
//! more `BASELINE_CHUNK` frames.

use std::fmt;

/// Capability token required by `sync_mode: "modern"` lobbies.
pub const CAPABILITY_MULTIPLAYER: &str = "modern_mp_v2";
/// Outer framed lobby/game protocol revision shared by every client and
/// server. State/input payload compatibility is negotiated separately through
/// `CODEC_VERSION` in JOIN/JOIN_ACCEPT.
pub const PROTO_VERSION: u8 = 1;
/// Version byte carried by every state/input message. Version 4 added
/// supplementary low-latency ordnance-spawn deltas that must not re-anchor
/// the coherent twelve-tick remote interpolation stream. Version 5 adds
/// lane-priority fragments with the same clock-preservation requirement.
/// Version 6 adds each player lane's independent active-waypoint cursor.
/// Version 7 adds multi-cannon servo command/state lanes.
/// Version 8 adds beam-rider designator servo/state lanes.
pub const CODEC_VERSION: u8 = 8;
/// `INPUT.flags` bit marking the dense exactly-once edge sequence
/// space. Continuous records use flag zero and their own independent newest-
/// wins sequence space. The split is required because one input quantum can
/// carry one continuous sample plus one retransmittable edge record.
pub const INPUT_FLAG_EDGE_SEQUENCE: u8 = 1 << 0;

/// State frame type constants. These intentionally do not reinterpret or
/// reorder the lobby/game frame types.
pub mod ty {
    /// C→S binary [`crate::Input`] (UDP preferred, TCP accepted).
    pub const INPUT: u8 = 64;
    /// S→C binary [`crate::InputAck`] (UDP preferred).
    pub const INPUT_ACK: u8 = 65;
    /// S→C binary [`crate::BaselineChunk`] (TCP only).
    pub const BASELINE_CHUNK: u8 = 66;
    /// C→S binary [`crate::BaselineAck`] (TCP).
    pub const BASELINE_ACK: u8 = 67;
    /// S→C binary [`crate::WorldDelta`] (UDP preferred, TCP fallback).
    pub const WORLD_DELTA: u8 = 68;
    /// C→S binary [`crate::ResyncRequest`] (TCP or UDP).
    pub const RESYNC_REQ: u8 = 69;
}

/// `WORLD_DELTA.flags`: this datagram is the mandatory update-tick
/// heartbeat. Every update tick emits at least one datagram with this bit.
pub const WORLD_DELTA_FLAG_HEARTBEAT: u8 = 1 << 0;
/// `WORLD_DELTA.flags`: a continuation datagram produced by bounded
/// packet splitting. Continuations carry the same tick and trailer but their
/// own monotonically increasing `update_seq`.
pub const WORLD_DELTA_FLAG_CONTINUATION: u8 = 1 << 1;
/// `WORLD_DELTA.flags`: a supplementary ordnance-spawn fragment emitted
/// between coherent update ticks. It carries fast-moving newborn object states
/// and same-tick events early, but it is not a coherent world snapshot and must
/// not advance lane/mission state or re-anchor the remote interpolation clock.
pub const WORLD_DELTA_FLAG_ORDNANCE_PRIORITY: u8 = 1 << 2;
/// `WORLD_DELTA.flags`: a supplementary lane-state fragment emitted
/// between coherent update ticks when fire-control command lanes refresh. It
/// may advance lane/mission state at its own server tick, but it is still not
/// a coherent object-world snapshot and must not re-anchor the remote
/// interpolation clock.
pub const WORLD_DELTA_FLAG_LANE_PRIORITY: u8 = 1 << 3;

/// Resync reason: the client has no complete baseline for the epoch.
pub const RESYNC_MISSING_BASELINE: u8 = 1;
/// Resync reason: a persistent world-delta sequence gap was observed.
pub const RESYNC_SEQUENCE_GAP: u8 = 2;
/// Resync reason: a frame names the wrong epoch.
pub const RESYNC_EPOCH_MISMATCH: u8 = 3;
/// Resync reason: object generation state cannot be reconciled.
pub const RESYNC_GENERATION_MISMATCH: u8 = 4;
/// Resync reason: a state frame failed decode.
pub const RESYNC_DECODE_FAILURE: u8 = 5;
/// Resync reason: the client reconnected or restarted its replica.
pub const RESYNC_RECONNECT: u8 = 6;

/// Result type used by every codec in this crate.
pub type WireResult<T> = Result<T, WireError>;

/// Checked-decode failure. No decoder panics on truncated or inconsistent
/// input; length and count errors are reported through this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    Truncated { needed: usize, remaining: usize },
    TrailingBytes(usize),
    UnsupportedCodec(u8),
    Invalid(&'static str),
    TooLarge(&'static str),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::Truncated { needed, remaining } => {
                write!(f, "truncated wire value: need {needed} bytes, have {remaining}")
            }
            WireError::TrailingBytes(count) => write!(f, "{count} trailing wire bytes"),
            WireError::UnsupportedCodec(version) => write!(f, "unsupported codec version {version}"),
            WireError::Invalid(message) => write!(f, "invalid wire value: {message}"),
            WireError::TooLarge(message) => write!(f, "wire value too large: {message}"),
        }
    }
}

impl std::error::Error for WireError {}

#[derive(Clone, Copy)]
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, count: usize) -> WireResult<&'a [u8]> {
        if self.remaining() < count {
            return Err(WireError::Truncated { needed: count, remaining: self.remaining() });
        }
        let start = self.pos;
        self.pos += count;
        Ok(&self.bytes[start..start + count])
    }

    fn u8(&mut self) -> WireResult<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> WireResult<u16> {
        let bytes = self.take(2)?;
        Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> WireResult<u32> {
        let bytes = self.take(4)?;
        Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> WireResult<u64> {
        let bytes = self.take(8)?;
        Ok(u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]))
    }

    fn i32(&mut self) -> WireResult<i32> {
        Ok(self.u32()? as i32)
    }

    fn i64(&mut self) -> WireResult<i64> {
        Ok(self.u64()? as i64)
    }

    fn finish(self) -> WireResult<()> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(WireError::TrailingBytes(self.remaining()))
        }
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_i32(out: &mut Vec<u8>, value: i32) {
    push_u32(out, value as u32);
}

fn push_i64(out: &mut Vec<u8>, value: i64) {
    push_u64(out, value as u64);
}

fn expect_codec(version: u8) -> WireResult<()> {
    if version == CODEC_VERSION {
        Ok(())
    } else {
        Err(WireError::UnsupportedCodec(version))
    }
}

/// `INPUT` (`0x40`): one client input quantum. Continuous state is
/// bytes 0..3 plus held levels in bytes 6/7; one-shot edge content rides in
/// the remaining fields exactly as defined by the oracle packed record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    pub codec_version: u8,
    pub epoch: u32,
    pub input_seq: u32,
    pub flags: u8,
    /// Nonzero exactly when `record` carries one-shot edge content.
    pub edge_count: u8,
    pub record: [u8; 8],
}

pub const INPUT_LEN: usize = 19;

impl Input {
    pub fn new(epoch: u32, input_seq: u32, record: [u8; 8]) -> Self {
        let has_edge = record_has_edge(record);
        Self {
            codec_version: CODEC_VERSION,
            epoch,
            input_seq,
            flags: if has_edge { INPUT_FLAG_EDGE_SEQUENCE } else { 0 },
            edge_count: u8::from(has_edge),
            record,
        }
    }
}

pub fn encode_input(input: &Input) -> Vec<u8> {
    let mut out = Vec::with_capacity(INPUT_LEN);
    out.push(input.codec_version);
    push_u32(&mut out, input.epoch);
    push_u32(&mut out, input.input_seq);
    out.push(input.flags);
    out.push(input.edge_count);
    out.extend_from_slice(&input.record);
    out
}

pub fn decode_input(payload: &[u8]) -> WireResult<Input> {
    let mut reader = Reader::new(payload);
    let input = Input {
        codec_version: reader.u8()?,
        epoch: reader.u32()?,
        input_seq: reader.u32()?,
        flags: reader.u8()?,
        edge_count: reader.u8()?,
        record: reader.take(8)?.try_into().map_err(|_| WireError::Invalid("input record"))?,
    };
    reader.finish()?;
    expect_codec(input.codec_version)?;
    if input.input_seq == 0 {
        // Zero is the empty acknowledgement frontier sentinel in
        // INPUT_ACK. Live client sequences therefore start at one;
        // accepting a zero sequence would make its edge application
        // indistinguishable from "no edge applied yet".
        return Err(WireError::Invalid("input_seq zero is reserved"));
    }
    validate_input_edge_claim(&input)?;
    Ok(input)
}

/// Validate internally inconsistent input claims. `epoch` is checked by the
/// epoch owner because the wire type itself is epoch-agnostic.
pub fn validate_input_edge_claim(input: &Input) -> WireResult<()> {
    let has_edge = record_has_edge(input.record);
    if (input.edge_count != 0) != has_edge {
        return Err(WireError::Invalid("edge_count does not match packed record"));
    }
    if input.flags & !INPUT_FLAG_EDGE_SEQUENCE != 0 {
        return Err(WireError::Invalid("unknown input flags"));
    }
    if (input.flags & INPUT_FLAG_EDGE_SEQUENCE != 0) != has_edge {
        return Err(WireError::Invalid("input sequence class does not match packed record"));
    }
    if input.input_seq == 0 {
        return Err(WireError::Invalid("input_seq zero is reserved"));
    }
    let frame = cg_core::OracleControlFrame::new(input.record);
    if frame.is_command() {
        // Odd byte 5 is the command-frame encoding. The implemented command
        // vocabulary is small; tags outside it cannot encode a command the
        // server knows how to apply and are rejected rather than interpreted
        // as cyclic input.
        let valid = matches!(
            frame.command_tag().unwrap_or(u8::MAX),
            cg_core::OracleControlFrame::COMMAND_RESPAWN_REQUEST
                | cg_core::OracleControlFrame::COMMAND_SIGNATURE_SUPPRESSION
                | cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER
                | cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET
                | cg_core::OracleControlFrame::COMMAND_PLAYBACK_DEBRIEF
                | cg_core::OracleControlFrame::COMMAND_END_MISSION
        );
        if !valid {
            return Err(WireError::Invalid("unknown packed command tag"));
        }
    }
    Ok(())
}

/// `INPUT_ACK` (`0x41`): per-lane acknowledgement frontier for the
/// receiving client's own input lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputAck {
    pub codec_version: u8,
    pub epoch: u32,
    pub server_tick: u64,
    pub newest_input_seq_seen: u32,
    pub newest_edge_seq_applied: u32,
    pub continuous_input_seq_applied: u32,
    pub dropped_invalid_inputs: u32,
}

pub const INPUT_ACK_LEN: usize = 29;

pub fn encode_input_ack(ack: &InputAck) -> Vec<u8> {
    let mut out = Vec::with_capacity(INPUT_ACK_LEN);
    out.push(ack.codec_version);
    push_u32(&mut out, ack.epoch);
    push_u64(&mut out, ack.server_tick);
    push_u32(&mut out, ack.newest_input_seq_seen);
    push_u32(&mut out, ack.newest_edge_seq_applied);
    push_u32(&mut out, ack.continuous_input_seq_applied);
    push_u32(&mut out, ack.dropped_invalid_inputs);
    out
}

pub fn decode_input_ack(payload: &[u8]) -> WireResult<InputAck> {
    let mut reader = Reader::new(payload);
    let ack = InputAck {
        codec_version: reader.u8()?,
        epoch: reader.u32()?,
        server_tick: reader.u64()?,
        newest_input_seq_seen: reader.u32()?,
        newest_edge_seq_applied: reader.u32()?,
        continuous_input_seq_applied: reader.u32()?,
        dropped_invalid_inputs: reader.u32()?,
    };
    reader.finish()?;
    expect_codec(ack.codec_version)?;
    Ok(ack)
}

/// `BASELINE_CHUNK` (`0x42`) fixed header plus a bounded payload
/// slice. Reassembly uses `(epoch, baseline_id, server_tick)` as identity;
/// a newer tick for the same stream baseline id supersedes an incomplete
/// recovery snapshot at the older tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaselineChunk {
    pub codec_version: u8,
    pub epoch: u32,
    pub baseline_id: u32,
    pub server_tick: u64,
    pub chunk_index: u16,
    pub chunk_count: u16,
    pub total_payload_len: u32,
    pub payload_chunk: Vec<u8>,
}

pub const BASELINE_CHUNK_HEADER_LEN: usize = 25;

pub fn encode_baseline_chunk(chunk: &BaselineChunk) -> Vec<u8> {
    let mut out = Vec::with_capacity(BASELINE_CHUNK_HEADER_LEN + chunk.payload_chunk.len());
    out.push(chunk.codec_version);
    push_u32(&mut out, chunk.epoch);
    push_u32(&mut out, chunk.baseline_id);
    push_u64(&mut out, chunk.server_tick);
    push_u16(&mut out, chunk.chunk_index);
    push_u16(&mut out, chunk.chunk_count);
    push_u32(&mut out, chunk.total_payload_len);
    out.extend_from_slice(&chunk.payload_chunk);
    out
}

pub fn decode_baseline_chunk(payload: &[u8]) -> WireResult<BaselineChunk> {
    let mut reader = Reader::new(payload);
    let chunk = BaselineChunk {
        codec_version: reader.u8()?,
        epoch: reader.u32()?,
        baseline_id: reader.u32()?,
        server_tick: reader.u64()?,
        chunk_index: reader.u16()?,
        chunk_count: reader.u16()?,
        total_payload_len: reader.u32()?,
        payload_chunk: reader.take(reader.remaining())?.to_vec(),
    };
    expect_codec(chunk.codec_version)?;
    if chunk.chunk_count == 0 {
        return Err(WireError::Invalid("baseline chunk_count is zero"));
    }
    if chunk.chunk_index >= chunk.chunk_count {
        return Err(WireError::Invalid("baseline chunk_index outside chunk_count"));
    }
    if usize::from(chunk.chunk_count) > 4096 {
        return Err(WireError::TooLarge("baseline chunk count"));
    }
    Ok(chunk)
}

/// Split a canonical baseline payload into bounded TCP chunks.
pub fn make_baseline_chunks(
    epoch: u32,
    baseline_id: u32,
    server_tick: u64,
    payload: &[u8],
    chunk_payload_cap: usize,
) -> WireResult<Vec<BaselineChunk>> {
    if chunk_payload_cap == 0 {
        return Err(WireError::Invalid("zero baseline chunk capacity"));
    }
    if payload.len() > u32::MAX as usize {
        return Err(WireError::TooLarge("baseline payload"));
    }
    let chunk_count = payload.len().div_ceil(chunk_payload_cap).max(1);
    if chunk_count > u16::MAX as usize {
        return Err(WireError::TooLarge("baseline chunk count"));
    }
    let total_payload_len = payload.len() as u32;
    let mut chunks = Vec::with_capacity(chunk_count);
    for index in 0..chunk_count {
        let start = index * chunk_payload_cap;
        let end = (start + chunk_payload_cap).min(payload.len());
        chunks.push(BaselineChunk {
            codec_version: CODEC_VERSION,
            epoch,
            baseline_id,
            server_tick,
            chunk_index: index as u16,
            chunk_count: chunk_count as u16,
            total_payload_len,
            payload_chunk: payload[start..end].to_vec(),
        });
    }
    Ok(chunks)
}

/// Incremental baseline chunk reassembler used by clients and tests. It is
/// transport-independent and validates chunk identity/extent before copying.
#[derive(Debug, Default)]
pub struct BaselineReassembler {
    epoch: Option<u32>,
    baseline_id: Option<u32>,
    server_tick: u64,
    total_payload_len: usize,
    chunks: Vec<Option<Vec<u8>>>,
    received: usize,
}

impl BaselineReassembler {
    /// Abandon any partially reassembled baseline. Recovery keyframes are
    /// superseding state, so callers may reset explicitly after a transport
    /// or epoch lifecycle boundary even when no baseline completed.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Add one decoded chunk. Duplicate identical chunks are idempotent;
    /// conflicting chunks are rejected. A newer baseline id or server tick
    /// supersedes an incomplete older baseline, which is essential after a
    /// dropped TCP chunk: otherwise the first recovery keyframe would be
    /// rejected forever merely because the earlier partial reassembly was
    /// never completable.
    /// Returns `Some(payload)` exactly when this chunk completes the baseline.
    pub fn add_chunk(&mut self, chunk: &BaselineChunk) -> WireResult<Option<Vec<u8>>> {
        if self.epoch.is_some_and(|epoch| epoch != chunk.epoch) {
            return Err(WireError::Invalid("baseline chunk epoch changed"));
        }
        if let Some(existing_id) = self.baseline_id {
            if chunk.baseline_id > existing_id {
                self.reset();
            } else if chunk.baseline_id != existing_id {
                return Err(WireError::Invalid("stale baseline chunk id"));
            } else if chunk.server_tick > self.server_tick {
                // Targeted recovery snapshots may reuse the stream's baseline
                // id at a newer authoritative tick. They are complete-state
                // replacements, so an incomplete older snapshot is obsolete
                // rather than an identity conflict.
                self.reset();
            } else if chunk.server_tick < self.server_tick {
                return Err(WireError::Invalid("stale baseline chunk tick"));
            }
        }
        let total = usize::try_from(chunk.total_payload_len)
            .map_err(|_| WireError::TooLarge("baseline payload length"))?;
        if total > 16 * 1024 * 1024 {
            return Err(WireError::TooLarge("baseline payload length"));
        }
        if self.chunks.is_empty() {
            self.epoch = Some(chunk.epoch);
            self.baseline_id = Some(chunk.baseline_id);
            self.server_tick = chunk.server_tick;
            self.total_payload_len = total;
            self.chunks = vec![None; usize::from(chunk.chunk_count)];
        }
        if self.server_tick != chunk.server_tick
            || self.total_payload_len != total
            || self.chunks.len() != usize::from(chunk.chunk_count)
        {
            return Err(WireError::Invalid("inconsistent baseline chunk metadata"));
        }
        let index = usize::from(chunk.chunk_index);
        let is_last = chunk.chunk_index + 1 == chunk.chunk_count;
        if is_last {
            let already = self.chunks[..index]
                .iter()
                .flatten()
                .map(Vec::len)
                .sum::<usize>();
            if already + chunk.payload_chunk.len() > total {
                return Err(WireError::Invalid("last baseline chunk overruns payload"));
            }
        } else if chunk.payload_chunk.is_empty() {
            return Err(WireError::Invalid("empty non-final baseline chunk"));
        }
        match self.chunks.get_mut(index) {
            Some(slot @ None) => {
                self.received += chunk.payload_chunk.len();
                *slot = Some(chunk.payload_chunk.clone());
            }
            Some(Some(existing)) if existing == &chunk.payload_chunk => {}
            Some(Some(_)) => return Err(WireError::Invalid("conflicting duplicate baseline chunk")),
            None => return Err(WireError::Invalid("baseline chunk index outside table")),
        }
        if self.chunks.iter().all(Option::is_some) {
            let mut payload = Vec::with_capacity(total);
            for part in self.chunks.iter().flatten() {
                payload.extend_from_slice(part);
            }
            if payload.len() != total {
                return Err(WireError::Invalid("reassembled baseline length mismatch"));
            }
            // A reassembler is reusable across refresh/resync keyframes. If
            // the completed identity were retained, the first chunk of the
            // next baseline would look like an identity conflict even though
            // newer baselines are the normal recovery path.
            self.reset();
            return Ok(Some(payload));
        }
        let _ = self.received;
        Ok(None)
    }
}

/// `BASELINE_ACK` (`0x43`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BaselineAck {
    pub codec_version: u8,
    pub epoch: u32,
    pub baseline_id: u32,
    pub applied_server_tick: u64,
}

pub const BASELINE_ACK_LEN: usize = 17;

pub fn encode_baseline_ack(ack: &BaselineAck) -> Vec<u8> {
    let mut out = Vec::with_capacity(BASELINE_ACK_LEN);
    out.push(ack.codec_version);
    push_u32(&mut out, ack.epoch);
    push_u32(&mut out, ack.baseline_id);
    push_u64(&mut out, ack.applied_server_tick);
    out
}

pub fn decode_baseline_ack(payload: &[u8]) -> WireResult<BaselineAck> {
    let mut reader = Reader::new(payload);
    let ack = BaselineAck {
        codec_version: reader.u8()?,
        epoch: reader.u32()?,
        baseline_id: reader.u32()?,
        applied_server_tick: reader.u64()?,
    };
    reader.finish()?;
    expect_codec(ack.codec_version)?;
    Ok(ack)
}

/// `RESYNC_REQ` (`0x45`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResyncRequest {
    pub codec_version: u8,
    pub epoch: u32,
    pub last_baseline_id: u32,
    pub highest_update_seq_seen: u64,
    pub reason: u8,
}

pub const RESYNC_REQ_LEN: usize = 18;

pub fn encode_resync_request(request: &ResyncRequest) -> Vec<u8> {
    let mut out = Vec::with_capacity(RESYNC_REQ_LEN);
    out.push(request.codec_version);
    push_u32(&mut out, request.epoch);
    push_u32(&mut out, request.last_baseline_id);
    push_u64(&mut out, request.highest_update_seq_seen);
    out.push(request.reason);
    out
}

pub fn decode_resync_request(payload: &[u8]) -> WireResult<ResyncRequest> {
    let mut reader = Reader::new(payload);
    let request = ResyncRequest {
        codec_version: reader.u8()?,
        epoch: reader.u32()?,
        last_baseline_id: reader.u32()?,
        highest_update_seq_seen: reader.u64()?,
        reason: reader.u8()?,
    };
    reader.finish()?;
    expect_codec(request.codec_version)?;
    if !(RESYNC_MISSING_BASELINE..=RESYNC_RECONNECT).contains(&request.reason) {
        return Err(WireError::Invalid("unknown resync reason"));
    }
    Ok(request)
}

/// Whether the packed oracle record carries any one-shot edge content.
/// Byte 5 odd command frames are edges even when every other one-shot field
/// happens to be zero.
pub fn record_has_edge(record: [u8; 8]) -> bool {
    // Byte 5 is not wholly one-shot state: bits 0x02/0x04 are held map-zoom
    // levels and bits 0x18 are the absolute map-detail mode. Only the 0xe0
    // waypoint-cycle quanta are edge content in a normal flight frame; an odd
    // low bit makes the whole byte a command tag and is covered separately.
    cg_core::OracleControlFrame::new(record).is_command()
        || record[4] != 0
        || record[5] & (7 << 5) != 0
        || record[6] & 7 != 0
        || record[7] & (3 << 4) != 0
}

/// Whether the first control dword of this packed record still carries the
/// input quantum's cyclic/collective axes. Parameter-bearing mapper commands
/// 0x0c/0x0d replace that dword with their command parameter, so those edge
/// records cannot refresh the lane's continuous stick state.
pub fn record_carries_continuous_axes(record: [u8; 8]) -> bool {
    let frame = cg_core::OracleControlFrame::new(record);
    !frame.is_command()
        || !matches!(
            frame.command_tag().unwrap_or(0),
            cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER
                | cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET
        )
}

/// Continuous component of a packed record: axes/collective plus the held
/// byte-6/7 level bits defined as server input state. Every fire/scan/
/// waypoint quantum, actuator pulse, targeting pulse, client-local map
/// control, and command parameter/tag is stripped.
pub fn continuous_part(record: [u8; 8]) -> [u8; 8] {
    let mut continuous = record;
    let frame = cg_core::OracleControlFrame::new(record);
    if frame.is_command() {
        // Only mapper commands 0x0c/0x0d replace the first control dword
        // with their parameter. Other command frames retain the assembled
        // axes/collective there, so stripping the command must not zero the
        // continuous aircraft state for that input quantum.
        let parameter_command = matches!(
            frame.command_tag().unwrap_or(0),
            cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER
                | cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET
        );
        if parameter_command {
            // The parameter dword is not a valid stick sample. Neutralize it
            // rather than leaving zero in byte 3, which is an absolute
            // collective-low position rather than a centered axis.
            continuous[..4].copy_from_slice(&[0, 0, 0, 128]);
        }
    }
    continuous[4] = 0;
    // The wire contract's continuous state is bytes 0..3 plus the held
    // byte-6/7 levels. Byte 5 carries no server-consumed continuous state:
    // its command tag or waypoint quanta are edge content, while map zoom
    // and detail bits are client-local presentation controls and strip out
    // rather than becoming sticky server input.
    continuous[5] = 0;
    continuous[6] &= !7;
    continuous[7] &= !(3 << 4);
    continuous
}

/// Merge at most one pending edge record onto the newest continuous state.
/// Normal flight frames keep the newest axes and held levels while OR-ing
/// actuator/targeting pulse bits and taking byte4/byte5 edge quanta from the
/// edge record. Parameter-bearing command frames must keep the command dword
/// in bytes 0..5; nonparameter commands retain the newer axes in bytes 0..3.
pub fn merge_edge_onto_continuous(continuous: [u8; 8], edge: [u8; 8]) -> [u8; 8] {
    let continuous = continuous_part(continuous);
    let edge_frame = cg_core::OracleControlFrame::new(edge);
    if edge_frame.is_command() {
        let mut merged = continuous;
        if matches!(
            edge_frame.command_tag().unwrap_or(0),
            cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER
                | cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET
        ) {
            merged[..6].copy_from_slice(&edge[..6]);
        } else {
            merged[..4].copy_from_slice(&continuous[..4]);
            merged[4] = edge[4];
            merged[5] = edge[5];
        }
        merged[6] = (continuous[6] & !7) | (edge[6] & 7);
        merged[7] = (continuous[7] & !(3 << 4)) | (edge[7] & (3 << 4));
        return merged;
    }
    let mut merged = continuous;
    merged[4] = edge[4];
    // Byte 5 contributes only one-shot waypoint-cycle quanta in a normal
    // flight frame. Its map zoom/detail bits are client-local presentation
    // controls, not server continuous state, so they must not be resurrected
    // from a retransmitted edge record.
    merged[5] = edge[5] & (7 << 5);
    merged[6] = (continuous[6] & !7) | (edge[6] & 7);
    merged[7] = (continuous[7] & !(3 << 4)) | (edge[7] & (3 << 4));
    merged
}

/// Generation-checked object identity as carried on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ObjectRef {
    pub valid: u8,
    pub index: u16,
    pub generation: u32,
}

impl ObjectRef {
    pub fn new(index: u32, generation: u32) -> Self {
        Self { valid: 1, index: index.min(u16::MAX as u32) as u16, generation }
    }

    pub fn invalid() -> Self {
        Self::default()
    }

    pub fn to_object_id(self) -> Option<cg_core::ObjectId> {
        (self.valid != 0).then(|| cg_core::ObjectId {
            index: u32::from(self.index),
            generation: self.generation,
        })
    }

    pub fn from_object_id(id: Option<cg_core::ObjectId>) -> Self {
        id.map(|id| Self::new(id.index, id.generation)).unwrap_or_default()
    }
}

fn write_object_ref(out: &mut Vec<u8>, value: ObjectRef) {
    out.push(value.valid);
    push_u16(out, value.index);
    push_u32(out, value.generation);
}

fn read_object_ref(reader: &mut Reader<'_>) -> WireResult<ObjectRef> {
    Ok(ObjectRef {
        valid: reader.u8()?,
        index: reader.u16()?,
        generation: reader.u32()?,
    })
}

/// Complete quantized object state projected in baselines and deltas. The
/// integer positions are the oracle's wrapping low-dword lanes; generation
/// plus index is the sole entity identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectState {
    pub server_tick: u64,
    pub index: u16,
    pub generation: u32,
    pub behavior: u8,
    pub alive: u8,
    /// 0 vacant/residue-inactive, 1 live, 2 retired residue.
    pub lifecycle: u8,
    pub unit: u16,
    /// Mission type-list index, or `u32::MAX` when the object has no type registration.
    pub type_index: u32,
    pub flags: u32,
    pub hull: i64,
    pub damage: i64,
    pub age: i64,
    pub x: i32,
    pub z: i32,
    pub alt: i32,
    pub vx: i32,
    pub vz: i32,
    pub vy: i32,
    pub pitch: u32,
    pub yaw: u32,
    pub roll: u32,
    pub rotor: i32,
    pub blast_radius: i32,
    /// coarse radius, horizontal radius, lower extent, upper extent.
    pub collision_extents: [i32; 4],
    /// Behavior-specific visual AI channels. Aircraft channels are route,
    /// control, target index/generation low bits, desired rotor/propulsion,
    /// desired collective, desired pitch, actual turret/gear lane, and fire
    /// request; ground channels use the same slot positions where defined.
    /// Structure objects use slot 7 for the animated-structure frame byte.
    pub visual_ai: [i32; 8],
    pub visual_target: ObjectRef,
    /// Ordnance/effect constructor or subtype channel.
    pub effect_ordnance: u32,
    pub paint: u8,
    /// Ordnance owner object-table index, or -1 when none/not ordnance.
    /// The wire field retains its v1 name; the value is the object slot the
    /// presentation boundary expects, not a player lane.
    pub ordnance_owner_slot: i32,
    pub route: u8,
    pub control_state: u8,
    pub sound_number: u8,
    pub sound_range_class: u8,
    pub sound_base_pitch: u32,
}

pub const OBJECT_ENTRY_LEN: usize = 167;

/// `visual_ai` slot carrying the low byte of an animated structure's
/// `DAT_00492d80` frame cell. The slot is used only for Structure and
/// Windsock objects, whose behavior families have no other visual-AI layout.
pub const VISUAL_AI_STRUCTURE_ANIMATION_FRAME: usize = 7;

/// `effect_ordnance` carries the missile guidance target in its low sixteen
/// bits and, for Effect-behavior objects, the resolved visual role plus the
/// `DAT_00492d80` flipbook frame in the upper bytes. Object slots are far
/// below 65536, effect roles are small positive tags, and stock flipbook
/// counts fit in one byte, so the packing is lossless for every current
/// producer.
pub fn pack_effect_ordnance(target: u32, effect_role: i64, effect_frame: i32) -> u32 {
    (target & u32::from(u16::MAX))
        | (((effect_role as u32) & u32::from(u8::MAX)) << 16)
        | (((effect_frame as u32) & u32::from(u8::MAX)) << 24)
}

pub fn effect_ordnance_target(packed: u32) -> u32 {
    packed & u32::from(u16::MAX)
}

pub fn effect_ordnance_role(packed: u32) -> i64 {
    i64::from(((packed >> 16) & u32::from(u8::MAX)) as u8)
}

pub fn effect_ordnance_frame(packed: u32) -> i32 {
    i32::from(((packed >> 24) & u32::from(u8::MAX)) as u8)
}

pub fn behavior_to_wire(behavior: cg_core::object::Behavior) -> u8 {
    match behavior {
        cg_core::object::Behavior::Helicopter => 0,
        cg_core::object::Behavior::FixedWing => 1,
        cg_core::object::Behavior::Vehicle => 2,
        cg_core::object::Behavior::Structure => 3,
        cg_core::object::Behavior::Windsock => 4,
        cg_core::object::Behavior::Projectile => 5,
        cg_core::object::Behavior::Bullet => 6,
        cg_core::object::Behavior::Hellfire => 7,
        cg_core::object::Behavior::Stinger => 8,
        cg_core::object::Behavior::Debris => 9,
        cg_core::object::Behavior::Effect => 10,
    }
}

pub fn behavior_from_wire(value: u8) -> WireResult<cg_core::object::Behavior> {
    match value {
        0 => Ok(cg_core::object::Behavior::Helicopter),
        1 => Ok(cg_core::object::Behavior::FixedWing),
        2 => Ok(cg_core::object::Behavior::Vehicle),
        3 => Ok(cg_core::object::Behavior::Structure),
        4 => Ok(cg_core::object::Behavior::Windsock),
        5 => Ok(cg_core::object::Behavior::Projectile),
        6 => Ok(cg_core::object::Behavior::Bullet),
        7 => Ok(cg_core::object::Behavior::Hellfire),
        8 => Ok(cg_core::object::Behavior::Stinger),
        9 => Ok(cg_core::object::Behavior::Debris),
        10 => Ok(cg_core::object::Behavior::Effect),
        _ => Err(WireError::Invalid("unknown object behavior")),
    }
}

pub fn encode_object_entry(object: &ObjectState, out: &mut Vec<u8>) {
    push_u64(out, object.server_tick);
    push_u16(out, object.index);
    push_u32(out, object.generation);
    out.push(object.behavior);
    out.push(object.alive);
    out.push(object.lifecycle);
    push_u16(out, object.unit);
    push_u32(out, object.type_index);
    push_u32(out, object.flags);
    push_i64(out, object.hull);
    push_i64(out, object.damage);
    push_i64(out, object.age);
    for value in [object.x, object.z, object.alt, object.vx, object.vz, object.vy] {
        push_i32(out, value);
    }
    push_u32(out, object.pitch);
    push_u32(out, object.yaw);
    push_u32(out, object.roll);
    push_i32(out, object.rotor);
    push_i32(out, object.blast_radius);
    for value in object.collision_extents {
        push_i32(out, value);
    }
    for value in object.visual_ai {
        push_i32(out, value);
    }
    write_object_ref(out, object.visual_target);
    push_u32(out, object.effect_ordnance);
    out.push(object.paint);
    push_i32(out, object.ordnance_owner_slot);
    out.push(object.route);
    out.push(object.control_state);
    out.push(object.sound_number);
    out.push(object.sound_range_class);
    push_u32(out, object.sound_base_pitch);
}

pub fn decode_object_entry(reader_payload: &[u8]) -> WireResult<ObjectState> {
    let mut reader = Reader::new(reader_payload);
    let object = read_object_entry(&mut reader)?;
    reader.finish()?;
    Ok(object)
}

fn read_object_entry(reader: &mut Reader<'_>) -> WireResult<ObjectState> {
    let object = ObjectState {
        server_tick: reader.u64()?,
        index: reader.u16()?,
        generation: reader.u32()?,
        behavior: reader.u8()?,
        alive: reader.u8()?,
        lifecycle: reader.u8()?,
        unit: reader.u16()?,
        type_index: reader.u32()?,
        flags: reader.u32()?,
        hull: reader.i64()?,
        damage: reader.i64()?,
        age: reader.i64()?,
        x: reader.i32()?,
        z: reader.i32()?,
        alt: reader.i32()?,
        vx: reader.i32()?,
        vz: reader.i32()?,
        vy: reader.i32()?,
        pitch: reader.u32()?,
        yaw: reader.u32()?,
        roll: reader.u32()?,
        rotor: reader.i32()?,
        blast_radius: reader.i32()?,
        collision_extents: [reader.i32()?, reader.i32()?, reader.i32()?, reader.i32()?],
        visual_ai: [
            reader.i32()?, reader.i32()?, reader.i32()?, reader.i32()?,
            reader.i32()?, reader.i32()?, reader.i32()?, reader.i32()?,
        ],
        visual_target: read_object_ref(reader)?,
        effect_ordnance: reader.u32()?,
        paint: reader.u8()?,
        ordnance_owner_slot: reader.i32()?,
        route: reader.u8()?,
        control_state: reader.u8()?,
        sound_number: reader.u8()?,
        sound_range_class: reader.u8()?,
        sound_base_pitch: reader.u32()?,
    };
    behavior_from_wire(object.behavior)?;
    if object.lifecycle > 2 {
        return Err(WireError::Invalid("unknown object lifecycle state"));
    }
    Ok(object)
}

/// Complete helicopter-dynamics state needed by ownship prediction and
/// authoritative rebasing. Field names and units mirror cg-core exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HelicopterDynamics {
    pub rotor_rail: i32,
    pub rotor_moving: u8,
    pub rotor_reversing: u8,
    pub rotor_out: i32,
    pub rotor_angle: u32,
    pub collective_eff: i32,
    pub stress: i32,
    pub rotor_health: i32,
    pub engine_health: i32,
    pub avionics_health: i32,
    pub armament_health: i32,
    pub stability_health: i32,
    pub gear_health: i32,
    pub last_hit_bearing: u32,
    pub gear_channel: i32,
    pub gear_moving: u8,
    pub gear_reversing: u8,
    pub descent: i32,
    pub lift_inst: i32,
    pub agl: i32,
    pub agl_prev: i32,
    pub agl_prev2: i32,
    pub target: i32,
    pub external_altitude_target: i32,
    pub gear_offset: i32,
    pub yaw_rate: i32,
    pub gun_elevation: i32,
    pub desired_gun_elevation: i32,
    pub gun_azimuth: i32,
    pub desired_gun_azimuth: i32,
    pub secondary_gun_elevation: i32,
    pub desired_secondary_gun_elevation: i32,
    pub secondary_gun_azimuth: i32,
    pub desired_secondary_gun_azimuth: i32,
    pub rocket_pitch_offset: i32,
    pub desired_rocket_pitch_offset: i32,
    pub rocket_yaw_offset: i32,
    pub desired_rocket_yaw_offset: i32,
    pub beam_pitch_offset: i32,
    pub desired_beam_pitch_offset: i32,
    pub beam_yaw_offset: i32,
    pub desired_beam_yaw_offset: i32,
    pub beam_flags: u8,
    pub active_cannon_mount: u8,
    pub fire_gate_pitch: u32,
    pub fire_gate_yaw: u32,
    pub fire_gate_roll: u32,
    pub sideslip: u32,
    pub airspeed: i32,
    pub rng: u32,
    pub ground_contact_prev: u8,
}

impl From<cg_core::helicopter_dynamics::HelicopterDynamics> for HelicopterDynamics {
    fn from(value: cg_core::helicopter_dynamics::HelicopterDynamics) -> Self {
        Self {
            rotor_rail: value.rotor_rail,
            rotor_moving: u8::from(value.rotor_moving),
            rotor_reversing: u8::from(value.rotor_reversing),
            rotor_out: value.rotor_out,
            rotor_angle: value.rotor_angle,
            collective_eff: value.collective_eff,
            stress: value.stress,
            rotor_health: value.rotor_health,
            engine_health: value.engine_health,
            avionics_health: value.avionics_health,
            armament_health: value.armament_health,
            stability_health: value.stability_health,
            gear_health: value.gear_health,
            last_hit_bearing: value.last_hit_bearing,
            gear_channel: value.gear_channel,
            gear_moving: u8::from(value.gear_moving),
            gear_reversing: u8::from(value.gear_reversing),
            descent: value.descent,
            lift_inst: value.lift_inst,
            agl: value.agl,
            agl_prev: value.agl_prev,
            agl_prev2: value.agl_prev2,
            target: value.target,
            external_altitude_target: value.external_altitude_target,
            gear_offset: value.gear_offset,
            yaw_rate: value.yaw_rate,
            gun_elevation: value.gun_elevation,
            desired_gun_elevation: value.desired_gun_elevation,
            gun_azimuth: value.gun_azimuth,
            desired_gun_azimuth: value.desired_gun_azimuth,
            secondary_gun_elevation: value.secondary_gun_elevation,
            desired_secondary_gun_elevation: value.desired_secondary_gun_elevation,
            secondary_gun_azimuth: value.secondary_gun_azimuth,
            desired_secondary_gun_azimuth: value.desired_secondary_gun_azimuth,
            active_cannon_mount: value.active_cannon_mount,
            rocket_pitch_offset: value.rocket_pitch_offset,
            desired_rocket_pitch_offset: value.desired_rocket_pitch_offset,
            rocket_yaw_offset: value.rocket_yaw_offset,
            desired_rocket_yaw_offset: value.desired_rocket_yaw_offset,
            beam_pitch_offset: value.beam_pitch_offset,
            desired_beam_pitch_offset: value.desired_beam_pitch_offset,
            beam_yaw_offset: value.beam_yaw_offset,
            desired_beam_yaw_offset: value.desired_beam_yaw_offset,
            beam_flags: value.beam_flags,
            fire_gate_pitch: value.fire_gate_pitch,
            fire_gate_yaw: value.fire_gate_yaw,
            fire_gate_roll: value.fire_gate_roll,
            sideslip: value.sideslip,
            airspeed: value.airspeed,
            rng: value.rng,
            ground_contact_prev: u8::from(value.ground_contact_prev),
        }
    }
}

impl From<HelicopterDynamics> for cg_core::helicopter_dynamics::HelicopterDynamics {
    fn from(value: HelicopterDynamics) -> Self {
        Self {
            rotor_rail: value.rotor_rail,
            rotor_moving: value.rotor_moving != 0,
            rotor_reversing: value.rotor_reversing != 0,
            rotor_out: value.rotor_out,
            rotor_angle: value.rotor_angle,
            collective_eff: value.collective_eff,
            stress: value.stress,
            rotor_health: value.rotor_health,
            engine_health: value.engine_health,
            avionics_health: value.avionics_health,
            armament_health: value.armament_health,
            stability_health: value.stability_health,
            gear_health: value.gear_health,
            last_hit_bearing: value.last_hit_bearing,
            gear_channel: value.gear_channel,
            gear_moving: value.gear_moving != 0,
            gear_reversing: value.gear_reversing != 0,
            descent: value.descent,
            lift_inst: value.lift_inst,
            agl: value.agl,
            agl_prev: value.agl_prev,
            agl_prev2: value.agl_prev2,
            target: value.target,
            external_altitude_target: value.external_altitude_target,
            gear_offset: value.gear_offset,
            yaw_rate: value.yaw_rate,
            gun_elevation: value.gun_elevation,
            desired_gun_elevation: value.desired_gun_elevation,
            gun_azimuth: value.gun_azimuth,
            desired_gun_azimuth: value.desired_gun_azimuth,
            secondary_gun_elevation: value.secondary_gun_elevation,
            desired_secondary_gun_elevation: value.desired_secondary_gun_elevation,
            secondary_gun_azimuth: value.secondary_gun_azimuth,
            desired_secondary_gun_azimuth: value.desired_secondary_gun_azimuth,
            active_cannon_mount: value.active_cannon_mount,
            rocket_pitch_offset: value.rocket_pitch_offset,
            desired_rocket_pitch_offset: value.desired_rocket_pitch_offset,
            rocket_yaw_offset: value.rocket_yaw_offset,
            desired_rocket_yaw_offset: value.desired_rocket_yaw_offset,
            beam_pitch_offset: value.beam_pitch_offset,
            desired_beam_pitch_offset: value.desired_beam_pitch_offset,
            beam_yaw_offset: value.beam_yaw_offset,
            desired_beam_yaw_offset: value.desired_beam_yaw_offset,
            beam_flags: value.beam_flags,
            fire_gate_pitch: value.fire_gate_pitch,
            fire_gate_yaw: value.fire_gate_yaw,
            fire_gate_roll: value.fire_gate_roll,
            sideslip: value.sideslip,
            airspeed: value.airspeed,
            rng: value.rng,
            ground_contact_prev: value.ground_contact_prev != 0,
        }
    }
}

fn write_dynamics(out: &mut Vec<u8>, value: &HelicopterDynamics) {
    push_i32(out, value.rotor_rail);
    out.push(value.rotor_moving);
    out.push(value.rotor_reversing);
    push_i32(out, value.rotor_out);
    push_u32(out, value.rotor_angle);
    for item in [
        value.collective_eff,
        value.stress,
        value.rotor_health,
        value.engine_health,
        value.avionics_health,
        value.armament_health,
        value.stability_health,
        value.gear_health,
    ] {
        push_i32(out, item);
    }
    push_u32(out, value.last_hit_bearing);
    push_i32(out, value.gear_channel);
    out.push(value.gear_moving);
    out.push(value.gear_reversing);
    for item in [
        value.descent,
        value.lift_inst,
        value.agl,
        value.agl_prev,
        value.agl_prev2,
        value.target,
        value.external_altitude_target,
        value.gear_offset,
        value.yaw_rate,
        value.gun_elevation,
        value.desired_gun_elevation,
        value.gun_azimuth,
        value.desired_gun_azimuth,
        value.secondary_gun_elevation,
        value.desired_secondary_gun_elevation,
        value.secondary_gun_azimuth,
        value.desired_secondary_gun_azimuth,
        value.rocket_pitch_offset,
        value.desired_rocket_pitch_offset,
        value.rocket_yaw_offset,
        value.desired_rocket_yaw_offset,
        value.beam_pitch_offset,
        value.desired_beam_pitch_offset,
        value.beam_yaw_offset,
        value.desired_beam_yaw_offset,
    ] {
        push_i32(out, item);
    }
    out.push(value.beam_flags);
    out.push(value.active_cannon_mount);
    push_u32(out, value.fire_gate_pitch);
    push_u32(out, value.fire_gate_yaw);
    push_u32(out, value.fire_gate_roll);
    push_u32(out, value.sideslip);
    push_i32(out, value.airspeed);
    push_u32(out, value.rng);
    out.push(value.ground_contact_prev);
}

fn read_dynamics(reader: &mut Reader<'_>) -> WireResult<HelicopterDynamics> {
    Ok(HelicopterDynamics {
        rotor_rail: reader.i32()?,
        rotor_moving: reader.u8()?,
        rotor_reversing: reader.u8()?,
        rotor_out: reader.i32()?,
        rotor_angle: reader.u32()?,
        collective_eff: reader.i32()?,
        stress: reader.i32()?,
        rotor_health: reader.i32()?,
        engine_health: reader.i32()?,
        avionics_health: reader.i32()?,
        armament_health: reader.i32()?,
        stability_health: reader.i32()?,
        gear_health: reader.i32()?,
        last_hit_bearing: reader.u32()?,
        gear_channel: reader.i32()?,
        gear_moving: reader.u8()?,
        gear_reversing: reader.u8()?,
        descent: reader.i32()?,
        lift_inst: reader.i32()?,
        agl: reader.i32()?,
        agl_prev: reader.i32()?,
        agl_prev2: reader.i32()?,
        target: reader.i32()?,
        external_altitude_target: reader.i32()?,
        gear_offset: reader.i32()?,
        yaw_rate: reader.i32()?,
        gun_elevation: reader.i32()?,
        desired_gun_elevation: reader.i32()?,
        gun_azimuth: reader.i32()?,
        desired_gun_azimuth: reader.i32()?,
        secondary_gun_elevation: reader.i32()?,
        desired_secondary_gun_elevation: reader.i32()?,
        secondary_gun_azimuth: reader.i32()?,
        desired_secondary_gun_azimuth: reader.i32()?,
        rocket_pitch_offset: reader.i32()?,
        desired_rocket_pitch_offset: reader.i32()?,
        rocket_yaw_offset: reader.i32()?,
        desired_rocket_yaw_offset: reader.i32()?,
        beam_pitch_offset: reader.i32()?,
        desired_beam_pitch_offset: reader.i32()?,
        beam_yaw_offset: reader.i32()?,
        desired_beam_yaw_offset: reader.i32()?,
        beam_flags: reader.u8()?,
        active_cannon_mount: reader.u8()?,
        fire_gate_pitch: reader.u32()?,
        fire_gate_yaw: reader.u32()?,
        fire_gate_roll: reader.u32()?,
        sideslip: reader.u32()?,
        airspeed: reader.i32()?,
        rng: reader.u32()?,
        ground_contact_prev: reader.u8()?,
    })
}

/// One target-memory slot in the player/HUD lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TargetMemorySlot {
    pub target: ObjectRef,
    pub weight: u32,
    pub x: i32,
    pub z: i32,
    pub alt: i32,
    pub valid: u8,
}

fn write_memory_slot(out: &mut Vec<u8>, slot: &TargetMemorySlot) {
    write_object_ref(out, slot.target);
    push_u32(out, slot.weight);
    push_i32(out, slot.x);
    push_i32(out, slot.z);
    push_i32(out, slot.alt);
    out.push(slot.valid);
}

fn read_memory_slot(reader: &mut Reader<'_>) -> WireResult<TargetMemorySlot> {
    Ok(TargetMemorySlot {
        target: read_object_ref(reader)?,
        weight: reader.u32()?,
        x: reader.i32()?,
        z: reader.i32()?,
        alt: reader.i32()?,
        valid: reader.u8()?,
    })
}

/// Complete player lane/HUD state used in baselines. Deltas use the same
/// complete entry so a datagram can rebase prediction without depending on
/// any earlier unacknowledged packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneState {
    pub server_tick: u64,
    pub lane: u8,
    pub object: ObjectRef,
    /// Per-slot ammunition counts indexed by weapon-slot ordinal. Eight
    /// lanes: the seven oracle classes plus the clean-room coaxial
    /// machine-gun class at index 7.
    pub weapons: [u32; 8],
    pub weapon_capacity: [u32; 8],
    pub selected_weapon: u8,
    pub current_target: ObjectRef,
    pub previous_target: ObjectRef,
    pub target_memory: [TargetMemorySlot; 6],
    pub target_memory_valid_count: i32,
    pub target_memory_active: u8,
    pub target_memory_countdown: i32,
    pub tracking_x: i32,
    pub tracking_z: i32,
    pub tracking_alt: i32,
    pub tracking_valid: u8,
    /// bit 0 memory mode, bit 1 priority mode, bit 2 memory scan pending.
    pub targeting_mode_bits: u8,
    pub queued_target_scans: u32,
    pub queued_waypoint_cycles: u8,
    /// This player lane's independent active player-route cursor.
    pub active_waypoint: u8,
    pub fire_quanta: u32,
    pub cannon_signature_timer: u8,
    pub signature_suppression_countdown: u32,
    pub signature_suppression_pending: u8,
    pub efams: u8,
    pub stores_rail: u32,
    pub rail_animating: u8,
    pub rail_reversing: u8,
    /// 255 means no pending hardpoint; otherwise oracle weapon-slot index.
    pub pending_hardpoint: u8,
    /// Hardpoint alternation counter - the mod-N generalization of the
    /// oracle's parity bit, cycled by the airframe's hardpoint count.
    pub hardpoint_counter: u8,
    /// Zero when no above-deck landing-support cue is active. Otherwise the
    /// two distance lanes carry the authoritative scan values used by the
    /// HUD cue; they are presentation state, not a client gameplay input.
    pub landing_cue_valid: u8,
    pub landing_cue_horizontal_distance: u32,
    pub landing_cue_effective_radius: u32,
    pub dynamics: HelicopterDynamics,
    /// Newest continuous input sequence the server had applied for this lane
    /// at `server_tick`. Ownship rebasing must use this frontier — not an
    /// independently ordered ack datagram — so the base state and the replay
    /// frontier always describe the same authoritative tick.
    pub continuous_input_seq_applied: u32,
    /// Newest exactly-once edge sequence the server had applied for this lane
    /// at `server_tick`. Actuator edges at or below this frontier are already
    /// represented in `dynamics`; later edges must be replayed by prediction.
    pub edge_input_seq_applied: u32,
    /// mission objectives, targets, others, neutral, fratricide,
    /// player kills, deaths.
    pub kill_stats: [u32; 7],
}

pub const LANE_ENTRY_LEN: usize = 515;

pub fn encode_lane_entry(lane: &LaneState, out: &mut Vec<u8>) {
    push_u64(out, lane.server_tick);
    out.push(lane.lane);
    write_object_ref(out, lane.object);
    for value in lane.weapons {
        push_u32(out, value);
    }
    for value in lane.weapon_capacity {
        push_u32(out, value);
    }
    out.push(lane.selected_weapon);
    write_object_ref(out, lane.current_target);
    write_object_ref(out, lane.previous_target);
    for slot in &lane.target_memory {
        write_memory_slot(out, slot);
    }
    push_i32(out, lane.target_memory_valid_count);
    out.push(lane.target_memory_active);
    push_i32(out, lane.target_memory_countdown);
    push_i32(out, lane.tracking_x);
    push_i32(out, lane.tracking_z);
    push_i32(out, lane.tracking_alt);
    out.push(lane.tracking_valid);
    out.push(lane.targeting_mode_bits);
    push_u32(out, lane.queued_target_scans);
    out.push(lane.queued_waypoint_cycles);
    out.push(lane.active_waypoint);
    push_u32(out, lane.fire_quanta);
    out.push(lane.cannon_signature_timer);
    push_u32(out, lane.signature_suppression_countdown);
    out.push(lane.signature_suppression_pending);
    out.push(lane.efams);
    push_u32(out, lane.stores_rail);
    out.push(lane.rail_animating);
    out.push(lane.rail_reversing);
    out.push(lane.pending_hardpoint);
    out.push(lane.hardpoint_counter);
    out.push(lane.landing_cue_valid);
    push_u32(out, lane.landing_cue_horizontal_distance);
    push_u32(out, lane.landing_cue_effective_radius);
    write_dynamics(out, &lane.dynamics);
    push_u32(out, lane.continuous_input_seq_applied);
    push_u32(out, lane.edge_input_seq_applied);
    for value in lane.kill_stats {
        push_u32(out, value);
    }
}

fn read_lane_entry(reader: &mut Reader<'_>) -> WireResult<LaneState> {
    let mut weapons = [0u32; 8];
    let mut weapon_capacity = [0u32; 8];
    let mut memory = [TargetMemorySlot::default(); 6];
    let mut kill_stats = [0u32; 7];
    let server_tick = reader.u64()?;
    let lane = reader.u8()?;
    let object = read_object_ref(reader)?;
    for value in &mut weapons {
        *value = reader.u32()?;
    }
    for value in &mut weapon_capacity {
        *value = reader.u32()?;
    }
    let selected_weapon = reader.u8()?;
    let current_target = read_object_ref(reader)?;
    let previous_target = read_object_ref(reader)?;
    for slot in &mut memory {
        *slot = read_memory_slot(reader)?;
    }
    let lane_state = LaneState {
        server_tick,
        lane,
        object,
        weapons,
        weapon_capacity,
        selected_weapon,
        current_target,
        previous_target,
        target_memory: memory,
        target_memory_valid_count: reader.i32()?,
        target_memory_active: reader.u8()?,
        target_memory_countdown: reader.i32()?,
        tracking_x: reader.i32()?,
        tracking_z: reader.i32()?,
        tracking_alt: reader.i32()?,
        tracking_valid: reader.u8()?,
        targeting_mode_bits: reader.u8()?,
        queued_target_scans: reader.u32()?,
        queued_waypoint_cycles: reader.u8()?,
        active_waypoint: reader.u8()?,
        fire_quanta: reader.u32()?,
        cannon_signature_timer: reader.u8()?,
        signature_suppression_countdown: reader.u32()?,
        signature_suppression_pending: reader.u8()?,
        efams: reader.u8()?,
        stores_rail: reader.u32()?,
        rail_animating: reader.u8()?,
        rail_reversing: reader.u8()?,
        pending_hardpoint: reader.u8()?,
        hardpoint_counter: reader.u8()?,
        landing_cue_valid: reader.u8()?,
        landing_cue_horizontal_distance: reader.u32()?,
        landing_cue_effective_radius: reader.u32()?,
        dynamics: read_dynamics(reader)?,
        continuous_input_seq_applied: reader.u32()?,
        edge_input_seq_applied: reader.u32()?,
        kill_stats: {
            for value in &mut kill_stats {
                *value = reader.u32()?;
            }
            kill_stats
        },
    };
    if lane_state.selected_weapon > 7 {
        return Err(WireError::Invalid("invalid selected weapon slot"));
    }
    if lane_state.landing_cue_valid > 1 {
        return Err(WireError::Invalid("invalid landing cue validity flag"));
    }
    Ok(lane_state)
}

pub fn decode_lane_entry(payload: &[u8]) -> WireResult<LaneState> {
    let mut reader = Reader::new(payload);
    let lane = read_lane_entry(&mut reader)?;
    reader.finish()?;
    Ok(lane)
}

/// Mission/objective/wingman state trailer appended to every world delta.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MissionTrailer {
    pub mission_state: i32,
    pub mission_ended: u8,
    pub objectives_remaining: i32,
    pub objectives_destroyed: i32,
    pub active_waypoint: u16,
    pub highest_waypoint: u16,
    /// Canonical v1 wingman team state: 0 unavailable, 1 down, 2 active.
    pub wingman_state: u8,
    pub wingman_order: u32,
    pub wingman_handoff_target: i32,
}

pub const MISSION_TRAILER_LEN: usize = 26;

fn write_mission_trailer(out: &mut Vec<u8>, trailer: &MissionTrailer) {
    push_i32(out, trailer.mission_state);
    out.push(trailer.mission_ended);
    push_i32(out, trailer.objectives_remaining);
    push_i32(out, trailer.objectives_destroyed);
    push_u16(out, trailer.active_waypoint);
    push_u16(out, trailer.highest_waypoint);
    out.push(trailer.wingman_state);
    push_u32(out, trailer.wingman_order);
    push_i32(out, trailer.wingman_handoff_target);
}

fn read_mission_trailer(reader: &mut Reader<'_>) -> WireResult<MissionTrailer> {
    Ok(MissionTrailer {
        mission_state: reader.i32()?,
        mission_ended: reader.u8()?,
        objectives_remaining: reader.i32()?,
        objectives_destroyed: reader.i32()?,
        active_waypoint: reader.u16()?,
        highest_waypoint: reader.u16()?,
        wingman_state: reader.u8()?,
        wingman_order: reader.u32()?,
        wingman_handoff_target: reader.i32()?,
    })
}

/// Stable one-shot presentation/lifecycle event. `kind` values are the
/// canonical projection vocabulary below; payload is kind-specific opaque
/// bytes whose layout is fixed by that kind (currently raw 12-byte DOS sound
/// names for trigger audio and empty for the scalar kinds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldEvent {
    pub event_id: u64,
    pub server_tick: u64,
    pub kind: u8,
    pub object: ObjectRef,
    pub x: i32,
    pub z: i32,
    pub alt: i32,
    pub a: i32,
    pub b: i32,
    pub payload: Vec<u8>,
}

pub mod event_kind {
    pub const POSITIONAL_SOUND: u8 = 1;
    pub const DIRECT_VOICE: u8 = 2;
    pub const LIFECYCLE_ALLOCATED: u8 = 3;
    pub const LIFECYCLE_RETIRED: u8 = 4;
    pub const TRIGGER_WIN: u8 = 5;
    pub const TRIGGER_LOSE: u8 = 6;
    pub const TRIGGER_END: u8 = 7;
    pub const TRIGGER_TEXT: u8 = 8;
    pub const TRIGGER_SOUND: u8 = 9;
    pub const GROUP_KILL: u8 = 10;
    pub const GROUP_VAPORIZE: u8 = 11;
    pub const GROUP_ROUTE: u8 = 12;
    pub const GROUP_SET_AI: u8 = 13;
    pub const CLEAR_COUNTER: u8 = 14;
    pub const ALERT: u8 = 15;
    pub const ATTACK: u8 = 16;
    pub const FLASH_HUD: u8 = 17;
    pub const PLAYER_RESPAWN: u8 = 18;
    pub const EXPLOSION: u8 = 19;
    pub const OBJECT_DEATH: u8 = 20;
}

pub const EVENT_FIXED_LEN: usize = 46;
pub const EVENT_MAX_PAYLOAD: usize = 512;

pub fn event_encoded_len(event: &WorldEvent) -> usize {
    EVENT_FIXED_LEN + event.payload.len()
}

pub fn encode_event_entry(event: &WorldEvent, out: &mut Vec<u8>) -> WireResult<()> {
    if event.payload.len() > EVENT_MAX_PAYLOAD {
        return Err(WireError::TooLarge("event payload"));
    }
    push_u64(out, event.event_id);
    push_u64(out, event.server_tick);
    out.push(event.kind);
    write_object_ref(out, event.object);
    push_i32(out, event.x);
    push_i32(out, event.z);
    push_i32(out, event.alt);
    push_i32(out, event.a);
    push_i32(out, event.b);
    push_u16(out, event.payload.len() as u16);
    out.extend_from_slice(&event.payload);
    Ok(())
}

fn read_event_entry(reader: &mut Reader<'_>) -> WireResult<WorldEvent> {
    let event = WorldEvent {
        event_id: reader.u64()?,
        server_tick: reader.u64()?,
        kind: reader.u8()?,
        object: read_object_ref(reader)?,
        x: reader.i32()?,
        z: reader.i32()?,
        alt: reader.i32()?,
        a: reader.i32()?,
        b: reader.i32()?,
        payload: {
            let len = usize::from(reader.u16()?);
            if len > EVENT_MAX_PAYLOAD {
                return Err(WireError::TooLarge("event payload"));
            }
            reader.take(len)?.to_vec()
        },
    };
    if !(event_kind::POSITIONAL_SOUND..=event_kind::OBJECT_DEATH).contains(&event.kind) {
        return Err(WireError::Invalid("unknown event kind"));
    }
    Ok(event)
}

pub fn decode_event_entry(payload: &[u8]) -> WireResult<WorldEvent> {
    let mut reader = Reader::new(payload);
    let event = read_event_entry(&mut reader)?;
    reader.finish()?;
    Ok(event)
}

/// One bounded world-update datagram payload. The counts in the fixed header
/// describe the vectors in this packet only; splitting a tick across packets
/// never splits an individual object/lane/event entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldDelta {
    pub codec_version: u8,
    pub epoch: u32,
    pub update_seq: u64,
    pub server_tick: u64,
    pub baseline_id: u32,
    pub flags: u8,
    pub objects: Vec<ObjectState>,
    pub lanes: Vec<LaneState>,
    pub events: Vec<WorldEvent>,
    pub mission: MissionTrailer,
}

pub const WORLD_DELTA_HEADER_LEN: usize = 31;

/// Read the fixed-header event count without decoding object/lane entries.
/// Bounded client queues use this to prefer dropping obsolete transform-only
/// datagrams while retaining once-only event carriers. `None` means the
/// payload is too short to be a well-formed world-delta header.
pub fn world_delta_header_event_count(payload: &[u8]) -> Option<usize> {
    if payload.len() < WORLD_DELTA_HEADER_LEN {
        return None;
    }
    Some(u16::from_le_bytes([payload[27], payload[28]]) as usize)
}

/// Read the fixed-header world-delta stream/priority flags without decoding
/// object, lane, or event entries.
pub fn world_delta_header_flags(payload: &[u8]) -> Option<u8> {
    if payload.len() < WORLD_DELTA_HEADER_LEN {
        return None;
    }
    Some(payload[30])
}

pub fn encode_world_delta(delta: &WorldDelta) -> WireResult<Vec<u8>> {
    if delta.objects.len() > u16::MAX as usize
        || delta.events.len() > u16::MAX as usize
        || delta.lanes.len() > u8::MAX as usize
    {
        return Err(WireError::TooLarge("world delta entry counts"));
    }
    let entry_bytes: usize = delta.objects.len() * OBJECT_ENTRY_LEN
        + delta.lanes.len() * LANE_ENTRY_LEN
        + delta.events.iter().map(event_encoded_len).sum::<usize>();
    let mut out = Vec::with_capacity(WORLD_DELTA_HEADER_LEN + entry_bytes + MISSION_TRAILER_LEN);
    out.push(delta.codec_version);
    push_u32(&mut out, delta.epoch);
    push_u64(&mut out, delta.update_seq);
    push_u64(&mut out, delta.server_tick);
    push_u32(&mut out, delta.baseline_id);
    push_u16(&mut out, delta.objects.len() as u16);
    push_u16(&mut out, delta.events.len() as u16);
    out.push(delta.lanes.len() as u8);
    out.push(delta.flags);
    for object in &delta.objects {
        encode_object_entry(object, &mut out);
    }
    for lane in &delta.lanes {
        encode_lane_entry(lane, &mut out);
    }
    for event in &delta.events {
        encode_event_entry(event, &mut out)?;
    }
    write_mission_trailer(&mut out, &delta.mission);
    Ok(out)
}

pub fn decode_world_delta(payload: &[u8]) -> WireResult<WorldDelta> {
    let mut reader = Reader::new(payload);
    let codec_version = reader.u8()?;
    let epoch = reader.u32()?;
    let update_seq = reader.u64()?;
    let server_tick = reader.u64()?;
    let baseline_id = reader.u32()?;
    let object_count = usize::from(reader.u16()?);
    let event_count = usize::from(reader.u16()?);
    let lane_count = usize::from(reader.u8()?);
    let flags = reader.u8()?;
    let mut objects = Vec::with_capacity(object_count.min(2048));
    for _ in 0..object_count {
        objects.push(read_object_entry(&mut reader)?);
    }
    let mut lanes = Vec::with_capacity(lane_count.min(10));
    for _ in 0..lane_count {
        lanes.push(read_lane_entry(&mut reader)?);
    }
    let mut events = Vec::with_capacity(event_count.min(256));
    for _ in 0..event_count {
        events.push(read_event_entry(&mut reader)?);
    }
    let mission = read_mission_trailer(&mut reader)?;
    reader.finish()?;
    expect_codec(codec_version)?;
    Ok(WorldDelta {
        codec_version,
        epoch,
        update_seq,
        server_tick,
        baseline_id,
        flags,
        objects,
        lanes,
        events,
        mission,
    })
}

/// Greedy bounded-datagram splitting. Lifecycle/event entries are never
/// dropped or subdivided; an individual entry larger than the bound is an
/// error rather than a silent loss. Empty input produces one heartbeat.
pub fn split_world_delta(delta: &WorldDelta, max_payload: usize) -> WireResult<Vec<WorldDelta>> {
    let fixed = WORLD_DELTA_HEADER_LEN + MISSION_TRAILER_LEN;
    if max_payload < fixed + OBJECT_ENTRY_LEN.min(LANE_ENTRY_LEN) {
        return Err(WireError::Invalid("world datagram bound below fixed entry size"));
    }
    for object in &delta.objects {
        if fixed + OBJECT_ENTRY_LEN > max_payload {
            return Err(WireError::TooLarge("object entry exceeds datagram bound"));
        }
        let _ = object;
    }
    for lane in &delta.lanes {
        if fixed + LANE_ENTRY_LEN > max_payload {
            return Err(WireError::TooLarge("lane entry exceeds datagram bound"));
        }
        let _ = lane;
    }
    for event in &delta.events {
        if fixed + event_encoded_len(event) > max_payload {
            return Err(WireError::TooLarge("event entry exceeds datagram bound"));
        }
    }

    let packet_count_estimate = 1 + (delta.objects.len() / 4) + (delta.lanes.len() / 2) + (delta.events.len() / 4);
    let mut packets = Vec::with_capacity(packet_count_estimate.min(64));
    let supplementary = delta.flags & (WORLD_DELTA_FLAG_ORDNANCE_PRIORITY | WORLD_DELTA_FLAG_LANE_PRIORITY) != 0;
    let initial_heartbeat = if supplementary { 0 } else { WORLD_DELTA_FLAG_HEARTBEAT };
    let mut current = WorldDelta {
        codec_version: delta.codec_version,
        epoch: delta.epoch,
        update_seq: delta.update_seq,
        server_tick: delta.server_tick,
        baseline_id: delta.baseline_id,
        flags: delta.flags | initial_heartbeat,
        objects: Vec::new(),
        lanes: Vec::new(),
        events: Vec::new(),
        mission: delta.mission,
    };
    let mut used = fixed;
    let flush = |current: &mut WorldDelta, packets: &mut Vec<WorldDelta>, used: &mut usize| {
        if !current.objects.is_empty() || !current.lanes.is_empty() || !current.events.is_empty() {
            let continuation_index = packets.len();
            if continuation_index > 0 {
                current.flags |= WORLD_DELTA_FLAG_CONTINUATION;
            }
            packets.push(std::mem::replace(
                current,
                WorldDelta {
                    codec_version: delta.codec_version,
                    epoch: delta.epoch,
                    update_seq: delta.update_seq,
                    server_tick: delta.server_tick,
                    baseline_id: delta.baseline_id,
                    flags: delta.flags | WORLD_DELTA_FLAG_CONTINUATION,
                    objects: Vec::new(),
                    lanes: Vec::new(),
                    events: Vec::new(),
                    mission: delta.mission,
                },
            ));
            *used = fixed;
        }
    };

    for object in &delta.objects {
        if used + OBJECT_ENTRY_LEN > max_payload {
            flush(&mut current, &mut packets, &mut used);
        }
        current.objects.push(object.clone());
        used += OBJECT_ENTRY_LEN;
    }
    for lane in &delta.lanes {
        if used + LANE_ENTRY_LEN > max_payload {
            flush(&mut current, &mut packets, &mut used);
        }
        current.lanes.push(lane.clone());
        used += LANE_ENTRY_LEN;
    }
    for event in &delta.events {
        let len = event_encoded_len(event);
        if used + len > max_payload {
            flush(&mut current, &mut packets, &mut used);
        }
        current.events.push(event.clone());
        used += len;
    }
    flush(&mut current, &mut packets, &mut used);
    if packets.is_empty() {
        packets.push(current);
    }
    // The caller owns update_seq assignment. Full snapshots make their first
    // packet the heartbeat; supplementary priority fragments never do.
    // Continuation bits distinguish additional split datagrams in either case.
    for (index, packet) in packets.iter_mut().enumerate() {
        if index == 0 {
            packet.flags &= !WORLD_DELTA_FLAG_CONTINUATION;
            if supplementary {
                packet.flags &= !WORLD_DELTA_FLAG_HEARTBEAT;
            } else {
                packet.flags |= WORLD_DELTA_FLAG_HEARTBEAT;
            }
        } else {
            // The first datagram of a full snapshot is the tick's heartbeat.
            // Continuations are additional complete-entry fragments of that
            // same update, not independent heartbeats; keeping the bits
            // distinct lets a client account stream liveness without mistaking
            // one split tick for several heartbeats.
            packet.flags = (packet.flags & !WORLD_DELTA_FLAG_HEARTBEAT) | WORLD_DELTA_FLAG_CONTINUATION;
        }
    }
    Ok(packets)
}

/// Canonical wind-vector state carried by baselines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Wind {
    pub vector_x: i32,
    pub vector_z: i32,
    pub direction: u32,
    pub strength: u32,
    pub jitter: u32,
    pub rng: u32,
}

fn write_wind(out: &mut Vec<u8>, wind: &Wind) {
    push_i32(out, wind.vector_x);
    push_i32(out, wind.vector_z);
    push_u32(out, wind.direction);
    push_u32(out, wind.strength);
    push_u32(out, wind.jitter);
    push_u32(out, wind.rng);
}

fn read_wind(reader: &mut Reader<'_>) -> WireResult<Wind> {
    Ok(Wind {
        vector_x: reader.i32()?,
        vector_z: reader.i32()?,
        direction: reader.u32()?,
        strength: reader.u32()?,
        jitter: reader.u32()?,
        rng: reader.u32()?,
    })
}

/// Reassembled canonical baseline payload. This is a complete authoritative
/// replica seed: objects, lanes, objective lanes, mission outcome state, and
/// wind state are all explicit and generation-checked where applicable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldBaseline {
    pub codec_version: u8,
    pub epoch: u32,
    pub baseline_id: u32,
    pub server_tick: u64,
    pub wind: Wind,
    pub objects: Vec<ObjectState>,
    pub lanes: Vec<LaneState>,
    pub objective_lanes: [i32; 64],
    pub mission: MissionTrailer,
}

pub fn encode_world_baseline(baseline: &WorldBaseline) -> WireResult<Vec<u8>> {
    if baseline.objects.len() > u16::MAX as usize || baseline.lanes.len() > u8::MAX as usize {
        return Err(WireError::TooLarge("baseline entry counts"));
    }
    let mut out = Vec::new();
    out.push(baseline.codec_version);
    push_u32(&mut out, baseline.epoch);
    push_u32(&mut out, baseline.baseline_id);
    push_u64(&mut out, baseline.server_tick);
    write_wind(&mut out, &baseline.wind);
    push_u16(&mut out, baseline.objects.len() as u16);
    out.push(baseline.lanes.len() as u8);
    for object in &baseline.objects {
        encode_object_entry(object, &mut out);
    }
    for lane in &baseline.lanes {
        encode_lane_entry(lane, &mut out);
    }
    for lane in baseline.objective_lanes {
        push_i32(&mut out, lane);
    }
    write_mission_trailer(&mut out, &baseline.mission);
    Ok(out)
}

pub fn decode_world_baseline(payload: &[u8]) -> WireResult<WorldBaseline> {
    let mut decoder = IncrementalBaselineDecoder::new(payload.to_vec());
    loop {
        match decoder.step(usize::MAX)? {
            IncrementalBaselineProgress::Working { .. } => {}
            IncrementalBaselineProgress::Complete(baseline) => return Ok(baseline),
        }
    }
}

/// Incremental result for the budgeted baseline decoder. `Working` carries
/// object progress so transports can expose backlog/forward-progress metrics;
/// no part of the baseline is exposed for application until `Complete`.
#[derive(Debug)]
pub enum IncrementalBaselineProgress {
    Working { objects_done: usize, object_count: usize },
    Complete(WorldBaseline),
}

/// Budgeted canonical baseline decoder. The byte format is fixed-width after
/// the header, so object entries can be decoded across several display frames
/// without exposing a partially applied world. This is a transport scheduling
/// aid only: the completed value is exactly the canonical baseline decoding.
pub struct IncrementalBaselineDecoder {
    payload: Vec<u8>,
    pos: usize,
    initialized: bool,
    codec_version: u8,
    epoch: u32,
    baseline_id: u32,
    server_tick: u64,
    wind: Wind,
    object_count: usize,
    lane_count: usize,
    objects: Vec<ObjectState>,
    lanes: Vec<LaneState>,
}

impl IncrementalBaselineDecoder {
    pub fn new(payload: Vec<u8>) -> Self {
        Self {
            payload,
            pos: 0,
            initialized: false,
            codec_version: 0,
            epoch: 0,
            baseline_id: 0,
            server_tick: 0,
            wind: Wind::default(),
            object_count: 0,
            lane_count: 0,
            objects: Vec::new(),
            lanes: Vec::new(),
        }
    }

    fn reader_at(&self, pos: usize) -> WireResult<Reader<'_>> {
        if pos > self.payload.len() {
            return Err(WireError::Truncated { needed: pos, remaining: self.payload.len() });
        }
        Ok(Reader::new(&self.payload[pos..]))
    }

    /// Decode at most `entry_budget` fixed-width object/lane entries. Small
    /// callers can pass 1; an unlimited caller passes `usize::MAX` and gets
    /// behavior identical to [`decode_world_baseline`].
    pub fn step(&mut self, entry_budget: usize) -> WireResult<IncrementalBaselineProgress> {
        let mut budget = entry_budget.max(1);
        if !self.initialized {
            let mut reader = Reader::new(&self.payload);
            self.codec_version = reader.u8()?;
            expect_codec(self.codec_version)?;
            self.epoch = reader.u32()?;
            self.baseline_id = reader.u32()?;
            self.server_tick = reader.u64()?;
            self.wind = read_wind(&mut reader)?;
            self.object_count = usize::from(reader.u16()?);
            self.lane_count = usize::from(reader.u8()?);
            self.objects = Vec::with_capacity(self.object_count.min(2048));
            self.lanes = Vec::with_capacity(self.lane_count.min(10));
            self.pos = reader.pos;
            self.initialized = true;
        }
        while self.objects.len() < self.object_count && budget != 0 {
            let object = {
                let mut reader = self.reader_at(self.pos)?;
                read_object_entry(&mut reader)?
            };
            self.pos += OBJECT_ENTRY_LEN;
            self.objects.push(object);
            budget = budget.saturating_sub(1);
        }
        if self.objects.len() < self.object_count {
            return Ok(IncrementalBaselineProgress::Working {
                objects_done: self.objects.len(),
                object_count: self.object_count,
            });
        }
        while self.lanes.len() < self.lane_count && budget != 0 {
            let lane = {
                let mut reader = self.reader_at(self.pos)?;
                read_lane_entry(&mut reader)?
            };
            self.pos += LANE_ENTRY_LEN;
            self.lanes.push(lane);
            budget = budget.saturating_sub(1);
        }
        if self.lanes.len() < self.lane_count {
            return Ok(IncrementalBaselineProgress::Working {
                objects_done: self.objects.len(),
                object_count: self.object_count,
            });
        }
        let mut reader = self.reader_at(self.pos)?;
        let mut objective_lanes = [0i32; 64];
        for lane in &mut objective_lanes {
            *lane = reader.i32()?;
        }
        let mission = read_mission_trailer(&mut reader)?;
        reader.finish()?;
        Ok(IncrementalBaselineProgress::Complete(WorldBaseline {
            codec_version: self.codec_version,
            epoch: self.epoch,
            baseline_id: self.baseline_id,
            server_tick: self.server_tick,
            wind: self.wind,
            objects: std::mem::take(&mut self.objects),
            lanes: std::mem::take(&mut self.lanes),
            objective_lanes,
            mission,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input() -> Input {
        Input::new(7, 42, [1, 2, 3, 0x80, 1, 0, 0x82, 0x01])
    }

    #[test]
    fn input_roundtrip_and_truncation_rejection() {
        let input = sample_input();
        let encoded = encode_input(&input);
        assert_eq!(encoded.len(), INPUT_LEN);
        assert_eq!(decode_input(&encoded).unwrap(), input);
        for len in 0..encoded.len() {
            assert!(decode_input(&encoded[..len]).is_err(), "len {len}");
        }
        let mut extended = encoded.clone();
        extended.push(0);
        assert!(matches!(decode_input(&extended), Err(WireError::TrailingBytes(1))));
    }

    #[test]
    fn input_sequence_zero_is_reserved_for_the_empty_ack_frontier() {
        let mut input = sample_input();
        input.input_seq = 0;
        assert!(matches!(
            decode_input(&encode_input(&input)),
            Err(WireError::Invalid("input_seq zero is reserved"))
        ));
    }

    #[test]
    fn input_rejects_inconsistent_edge_claims_and_unknown_commands() {
        let edge = Input::new(7, 42, [0, 0, 0, 0x80, 0, 0, 1, 0]);
        assert!(record_has_edge(edge.record));

        let mut missing_edge = edge;
        missing_edge.edge_count = 0;
        assert!(matches!(
            decode_input(&encode_input(&missing_edge)),
            Err(WireError::Invalid("edge_count does not match packed record"))
        ));

        let mut wrong_sequence_class = edge;
        wrong_sequence_class.flags = 0;
        assert!(matches!(
            decode_input(&encode_input(&wrong_sequence_class)),
            Err(WireError::Invalid("input sequence class does not match packed record"))
        ));

        let unknown_command = Input::new(7, 43, [0, 0, 0, 0x80, 0, (0x03 << 1) | 1, 0, 0]);
        assert!(matches!(
            decode_input(&encode_input(&unknown_command)),
            Err(WireError::Invalid("unknown packed command tag"))
        ));
    }

    #[test]
    fn input_ack_roundtrip() {
        let ack = InputAck {
            codec_version: CODEC_VERSION,
            epoch: 3,
            server_tick: 99,
            newest_input_seq_seen: 50,
            newest_edge_seq_applied: 44,
            continuous_input_seq_applied: 50,
            dropped_invalid_inputs: 2,
        };
        assert_eq!(decode_input_ack(&encode_input_ack(&ack)).unwrap(), ack);
        assert!(decode_input_ack(&encode_input_ack(&ack)[..12]).is_err());
    }

    #[test]
    fn baseline_chunk_roundtrip_reassembly_and_rejection() {
        let payload: Vec<u8> = (0..100u32).map(|v| v as u8).collect();
        let chunks = make_baseline_chunks(4, 9, 77, &payload, 17).unwrap();
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert_eq!(decode_baseline_chunk(&encode_baseline_chunk(chunk)).unwrap(), *chunk);
        }
        let mut reassembler = BaselineReassembler::default();
        let mut complete = None;
        for chunk in chunks.iter().rev() {
            complete = reassembler.add_chunk(chunk).unwrap();
        }
        assert_eq!(complete, Some(payload));
        let mut bad = encode_baseline_chunk(&chunks[0]);
        bad.truncate(BASELINE_CHUNK_HEADER_LEN - 1);
        assert!(decode_baseline_chunk(&bad).is_err());
    }

    #[test]
    fn baseline_ack_roundtrip_uses_canonical_length() {
        let ack = BaselineAck { codec_version: CODEC_VERSION, epoch: 3, baseline_id: 4, applied_server_tick: 99 };
        let encoded = encode_baseline_ack(&ack);
        assert_eq!(encoded.len(), BASELINE_ACK_LEN);
        assert_eq!(decode_baseline_ack(&encoded).unwrap(), ack);
        assert!(decode_baseline_ack(&encoded[..encoded.len() - 1]).is_err());
    }

    #[test]
    fn resync_roundtrip_and_reason_rejection() {
        let request = ResyncRequest {
            codec_version: CODEC_VERSION,
            epoch: 1,
            last_baseline_id: 2,
            highest_update_seq_seen: 3,
            reason: RESYNC_SEQUENCE_GAP,
        };
        assert_eq!(encode_resync_request(&request).len(), RESYNC_REQ_LEN);
        assert_eq!(decode_resync_request(&encode_resync_request(&request)).unwrap(), request);
        let mut invalid = request;
        invalid.reason = 99;
        assert!(decode_resync_request(&encode_resync_request(&invalid)).is_err());
    }

    fn sample_object() -> ObjectState {
        ObjectState {
            server_tick: 10,
            index: 12,
            generation: 3,
            behavior: 0,
            alive: 1,
            lifecycle: 1,
            unit: 7,
            type_index: 10,
            flags: 0xff,
            hull: 100,
            damage: 2,
            age: 30,
            x: -5,
            z: 6,
            alt: 7,
            vx: 8,
            vz: 9,
            vy: 10,
            pitch: 11,
            yaw: 12,
            roll: 13,
            rotor: 14,
            blast_radius: 15,
            collision_extents: [1, 2, 3, 4],
            visual_ai: [5, 6, 7, 8, 9, 10, 11, 12],
            visual_target: ObjectRef::new(20, 4),
            effect_ordnance: 99,
            paint: 3,
            ordnance_owner_slot: 1,
            route: 2,
            control_state: 3,
            sound_number: 4,
            sound_range_class: 5,
            sound_base_pitch: 0x10000,
        }
    }

    fn sample_lane() -> LaneState {
        LaneState {
            server_tick: 10,
            lane: 1,
            object: ObjectRef::new(0, 1),
            weapons: [1, 2, 3, 4, 5, 6, 7, 8],
            weapon_capacity: [8, 7, 6, 5, 4, 3, 2, 1],
            selected_weapon: 1,
            current_target: ObjectRef::new(10, 1),
            previous_target: ObjectRef::invalid(),
            target_memory: [TargetMemorySlot::default(); 6],
            target_memory_valid_count: 0,
            target_memory_active: 0,
            target_memory_countdown: 0,
            tracking_x: 1,
            tracking_z: 2,
            tracking_alt: 3,
            tracking_valid: 1,
            targeting_mode_bits: 3,
            queued_target_scans: 2,
            queued_waypoint_cycles: 1,
            active_waypoint: 3,
            fire_quanta: 4,
            cannon_signature_timer: 5,
            signature_suppression_countdown: 6,
            signature_suppression_pending: 0,
            efams: 1,
            stores_rail: 7,
            rail_animating: 1,
            rail_reversing: 0,
            pending_hardpoint: 255,
            hardpoint_counter: 0,
            landing_cue_valid: 1,
            landing_cue_horizontal_distance: 123,
            landing_cue_effective_radius: 456,
            dynamics: {
                let mut dynamics = cg_core::helicopter_dynamics::HelicopterDynamics::default();
                dynamics.secondary_gun_azimuth = 1234;
                dynamics.desired_secondary_gun_azimuth = -2345;
                dynamics.secondary_gun_elevation = 3456;
                dynamics.desired_secondary_gun_elevation = -4567;
                dynamics.active_cannon_mount = 1;
                dynamics.into()
            },
            continuous_input_seq_applied: 11,
            edge_input_seq_applied: 9,
            kill_stats: [1, 2, 3, 4, 5, 6, 7],
        }
    }

    #[test]
    fn effect_ordnance_packing_preserves_target_role_and_frame() {
        let packed = pack_effect_ordnance(0x1234, cg_core::sim::EFFECT_ROLE_SMOKE_CHILD, 31);
        assert_eq!(effect_ordnance_target(packed), 0x1234);
        assert_eq!(effect_ordnance_role(packed), cg_core::sim::EFFECT_ROLE_SMOKE_CHILD);
        assert_eq!(effect_ordnance_frame(packed), 31);
    }

    #[test]
    fn object_and_lane_roundtrips() {
        let object = sample_object();
        let mut encoded = Vec::new();
        encode_object_entry(&object, &mut encoded);
        assert_eq!(encoded.len(), OBJECT_ENTRY_LEN);
        assert_eq!(decode_object_entry(&encoded).unwrap(), object);

        let lane = sample_lane();
        let mut encoded = Vec::new();
        encode_lane_entry(&lane, &mut encoded);
        assert_eq!(encoded.len(), LANE_ENTRY_LEN);
        assert_eq!(decode_lane_entry(&encoded).unwrap(), lane);
        assert!(decode_lane_entry(&encoded[..encoded.len() - 1]).is_err());
    }

    #[test]
    fn world_delta_roundtrip_and_split_preserves_entries() {
        let trailer = MissionTrailer {
            mission_state: 0,
            mission_ended: 0,
            objectives_remaining: 4,
            objectives_destroyed: 2,
            active_waypoint: 1,
            highest_waypoint: 1,
            wingman_state: 1,
            wingman_order: 0,
            wingman_handoff_target: -1,
        };
        let delta = WorldDelta {
            codec_version: CODEC_VERSION,
            epoch: 2,
            update_seq: 20,
            server_tick: 100,
            baseline_id: 1,
            flags: 0,
            objects: vec![sample_object(); 8],
            lanes: vec![sample_lane()],
            events: vec![WorldEvent {
                event_id: 1,
                server_tick: 100,
                kind: event_kind::POSITIONAL_SOUND,
                object: ObjectRef::invalid(),
                x: 1,
                z: 2,
                alt: 3,
                a: 7,
                b: 2,
                payload: vec![],
            }],
            mission: trailer,
        };
        let encoded = encode_world_delta(&delta).unwrap();
        assert_eq!(decode_world_delta(&encoded).unwrap(), delta);
        assert_eq!(world_delta_header_event_count(&encoded), Some(1));
        let mut without_events = delta.clone();
        without_events.events.clear();
        let encoded_without_events = encode_world_delta(&without_events).unwrap();
        assert_eq!(world_delta_header_event_count(&encoded_without_events), Some(0));
        assert_eq!(world_delta_header_event_count(&encoded[..20]), None);
        assert!(decode_world_delta(&encoded[..encoded.len() - 3]).is_err());

        let packets = split_world_delta(&delta, 700).unwrap();
        assert!(packets.len() > 1);
        assert_eq!(packets.iter().map(|p| p.objects.len()).sum::<usize>(), 8);
        assert_eq!(packets.iter().map(|p| p.events.len()).sum::<usize>(), 1);
        assert_eq!(packets[0].flags & WORLD_DELTA_FLAG_HEARTBEAT, WORLD_DELTA_FLAG_HEARTBEAT);
        assert_eq!(packets[0].flags & WORLD_DELTA_FLAG_CONTINUATION, 0);
        for packet in &packets[1..] {
            assert_eq!(packet.flags & WORLD_DELTA_FLAG_CONTINUATION, WORLD_DELTA_FLAG_CONTINUATION);
            assert_eq!(packet.flags & WORLD_DELTA_FLAG_HEARTBEAT, 0, "split fragments are not extra heartbeats");
        }
        for packet in &packets {
            assert!(encode_world_delta(packet).unwrap().len() <= 700);
        }

        let mut priority_delta = delta.clone();
        priority_delta.flags = WORLD_DELTA_FLAG_ORDNANCE_PRIORITY;
        priority_delta.lanes.clear();
        let priority_packets = split_world_delta(&priority_delta, 700).unwrap();
        assert!(priority_packets.len() > 1);
        assert_eq!(priority_packets[0].flags & WORLD_DELTA_FLAG_HEARTBEAT, 0);
        assert_eq!(
            priority_packets[0].flags & WORLD_DELTA_FLAG_ORDNANCE_PRIORITY,
            WORLD_DELTA_FLAG_ORDNANCE_PRIORITY
        );
        for packet in &priority_packets[1..] {
            assert_eq!(packet.flags & WORLD_DELTA_FLAG_HEARTBEAT, 0);
            assert_eq!(
                packet.flags & WORLD_DELTA_FLAG_ORDNANCE_PRIORITY,
                WORLD_DELTA_FLAG_ORDNANCE_PRIORITY
            );
            assert_eq!(packet.flags & WORLD_DELTA_FLAG_CONTINUATION, WORLD_DELTA_FLAG_CONTINUATION);
        }

        let mut lane_priority_delta = delta.clone();
        lane_priority_delta.flags = WORLD_DELTA_FLAG_LANE_PRIORITY;
        lane_priority_delta.events.clear();
        let lane_packets = split_world_delta(&lane_priority_delta, 700).unwrap();
        assert!(lane_packets.len() > 1);
        assert_eq!(lane_packets[0].flags & WORLD_DELTA_FLAG_HEARTBEAT, 0);
        assert_eq!(
            lane_packets[0].flags & WORLD_DELTA_FLAG_LANE_PRIORITY,
            WORLD_DELTA_FLAG_LANE_PRIORITY
        );
        assert_eq!(lane_packets.iter().map(|p| p.objects.len()).sum::<usize>(), 8);
        assert_eq!(lane_packets.iter().map(|p| p.lanes.len()).sum::<usize>(), 1);
        for packet in &lane_packets[1..] {
            assert_eq!(packet.flags & WORLD_DELTA_FLAG_HEARTBEAT, 0);
            assert_eq!(
                packet.flags & WORLD_DELTA_FLAG_LANE_PRIORITY,
                WORLD_DELTA_FLAG_LANE_PRIORITY
            );
            assert_eq!(packet.flags & WORLD_DELTA_FLAG_CONTINUATION, WORLD_DELTA_FLAG_CONTINUATION);
        }
    }

    #[test]
    fn baseline_roundtrip() {
        let baseline = WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 2,
            baseline_id: 3,
            server_tick: 100,
            wind: Wind { vector_x: 1, vector_z: 2, direction: 3, strength: 4, jitter: 5, rng: 6 },
            objects: vec![sample_object()],
            lanes: vec![sample_lane()],
            objective_lanes: [1i32; 64],
            mission: MissionTrailer::default(),
        };
        let encoded = encode_world_baseline(&baseline).unwrap();
        assert_eq!(decode_world_baseline(&encoded).unwrap(), baseline);
        assert!(decode_world_baseline(&encoded[..encoded.len() - 1]).is_err());
    }

    #[test]
    fn continuous_and_edge_merge_semantics() {
        let latest = [0x11, 0x22, 0x33, 0x90, 0, 0, 0x82, 0xc1];
        let edge = [0x7f, 0x7f, 0x7f, 0xff, 0x12, 0x20, 0x07, 0x30];
        let merged = merge_edge_onto_continuous(latest, edge);
        assert_eq!(&merged[..4], &[0x11, 0x22, 0x33, 0x90]);
        assert_eq!(merged[4], 0x12);
        assert_eq!(merged[5], 0x20);
        assert_eq!(merged[6] & 0x07, 0x07);
        assert_eq!(merged[6] & 0x82, 0x82);
        assert_eq!(merged[7] & 0x30, 0x30);
        assert_eq!(merged[7] & 0xc1, 0xc1);
    }

    #[test]
    fn map_zoom_and_mode_levels_do_not_create_edge_records() {
        let mut record = [0; 8];
        record[5] = 0x18 | 0x04 | 0x02;
        assert!(!record_has_edge(record));
        assert_eq!(continuous_part(record)[5], 0, "map mode/zoom are client-local and strip from server input");
        record[5] |= 0x20;
        assert!(record_has_edge(record), "waypoint-cycle quanta remain edge content");
        assert_eq!(continuous_part(record)[5], 0, "waypoint quanta are stripped");
    }

    #[test]
    fn edge_merge_strips_client_local_map_bits() {
        let latest = [0x11, 0x22, 0x33, 0x90, 0, 0x18, 0x80, 0xc0];
        let stale_edge = [0x7f, 0x7f, 0x7f, 0xff, 0x12, 0x20 | 0x04, 0x07, 0x30];
        let merged = merge_edge_onto_continuous(latest, stale_edge);
        assert_eq!(merged[5], 0x20, "only waypoint quanta survive; stale map bits do not");
    }

    #[test]
    fn continuous_part_strips_every_actuator_pulse_exactly_once() {
        let edged = [1, 2, 3, 4, 0, 0, 0xff, 0xff];
        let continuous = continuous_part(edged);
        assert_eq!(&continuous[..4], &[1, 2, 3, 4]);
        assert_eq!(continuous[6] & 0x07, 0, "gear/rotor/stores pulses must be edge-only");
        assert_eq!(continuous[6] & 0xf8, 0xf8, "held byte-6 levels survive");
        assert_eq!(continuous[7] & 0x30, 0, "targeting pulses must be edge-only");
        assert_eq!(continuous[7] & 0xcf, 0xcf, "weapon and absolute target-mode bits survive");
    }

    #[test]
    fn continuous_part_preserves_nonparameter_command_axes() {
        let end_mission = (cg_core::OracleControlFrame::COMMAND_END_MISSION << 1) | 1;
        let record = [0x11, 0x22, 0x33, 0x90, 7, end_mission, 0xff, 0xff];
        let continuous = continuous_part(record);
        assert_eq!(&continuous[..4], &[0x11, 0x22, 0x33, 0x90]);
        assert_eq!(continuous[4], 0);
        assert_eq!(continuous[5], 0);
    }

    #[test]
    fn continuous_part_does_not_treat_parameter_command_bytes_as_axes() {
        let wingman_order = (cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER << 1) | 1;
        let record = [0x78, 0x56, 0x34, 0x12, 0, wingman_order, 0, 0];
        assert_eq!(&continuous_part(record)[..4], &[0, 0, 0, 0x80]);
    }

    #[test]
    fn command_edge_merge_preserves_parameter_or_newest_axes_as_appropriate() {
        let latest = [0x11, 0x22, 0x33, 0x90, 0, 0, 0x80, 0xc0];
        let wingman_order = (cg_core::OracleControlFrame::COMMAND_WINGMAN_ORDER << 1) | 1;
        let parameter_edge = [0x78, 0x56, 0x34, 0x12, 0, wingman_order, 0x02, 0x10];
        let merged = merge_edge_onto_continuous(latest, parameter_edge);
        assert_eq!(&merged[..6], &parameter_edge[..6], "parameter commands keep their command dword/tag");
        assert_eq!(merged[6] & 0x07, 0x02);
        assert_eq!(merged[7] & 0x30, 0x10);

        let end_mission = (cg_core::OracleControlFrame::COMMAND_END_MISSION << 1) | 1;
        let command_edge = [0x7f, 0x7f, 0x7f, 0xff, 0, end_mission, 0, 0];
        let merged = merge_edge_onto_continuous(latest, command_edge);
        assert_eq!(&merged[..4], &latest[..4], "nonparameter commands keep newest axes");
        assert_eq!(merged[5], end_mission);
    }

    #[test]
    fn reassembler_is_reusable_and_newer_baseline_supersedes_incomplete() {
        let first_payload: Vec<u8> = (0..40u32).map(|v| v as u8).collect();
        let second_payload: Vec<u8> = (40..90u32).map(|v| v as u8).collect();
        let first = make_baseline_chunks(4, 1, 77, &first_payload, 17).unwrap();
        let second = make_baseline_chunks(4, 2, 90, &second_payload, 17).unwrap();
        assert!(first.len() > 1 && second.len() > 1);

        let mut reassembler = BaselineReassembler::default();
        assert_eq!(reassembler.add_chunk(&first[0]).unwrap(), None);
        // The first baseline can no longer complete after losing its remaining
        // TCP chunks; the refresh keyframe must still be accepted.
        let mut complete = None;
        for chunk in &second {
            complete = reassembler.add_chunk(chunk).unwrap();
        }
        assert_eq!(complete, Some(second_payload.clone()));

        // Completion resets the assembly identity, so the next refresh does
        // not require callers to reconstruct the reassembler.
        let third = make_baseline_chunks(4, 3, 120, &second_payload, 17).unwrap();
        let mut complete = None;
        for chunk in &third {
            complete = reassembler.add_chunk(chunk).unwrap();
        }
        assert_eq!(complete, Some(second_payload));
    }

    #[test]
    fn reassembler_newer_tick_supersedes_same_baseline_id() {
        let old_payload: Vec<u8> = (0..40u32).map(|v| v as u8).collect();
        let new_payload: Vec<u8> = (90..140u32).map(|v| v as u8).collect();
        let old_chunks = make_baseline_chunks(4, 7, 100, &old_payload, 17).unwrap();
        let new_chunks = make_baseline_chunks(4, 7, 112, &new_payload, 17).unwrap();
        assert!(old_chunks.len() > 1 && new_chunks.len() > 1);

        let mut reassembler = BaselineReassembler::default();
        assert_eq!(reassembler.add_chunk(&old_chunks[0]).unwrap(), None);
        let mut complete = None;
        for chunk in &new_chunks {
            complete = reassembler.add_chunk(chunk).unwrap();
        }
        assert_eq!(complete, Some(new_payload));

        // While a newer same-id snapshot is partially assembled, a fragment
        // belonging to its superseded older tick is explicitly stale.
        let mut partial = BaselineReassembler::default();
        assert_eq!(partial.add_chunk(&new_chunks[0]).unwrap(), None);
        assert!(partial.add_chunk(&old_chunks[0]).is_err());
    }
}
