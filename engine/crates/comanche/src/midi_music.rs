//! Standard MIDI File timing parser for mission music cues.
//!
//! rustysynth owns musical event synthesis but does not expose its merged event
//! list. This small parser independently extracts controller-63 cue positions
//! and end-of-track timing from SMF bytes. It implements the parts of the
//! oracle loader relevant to timing: format 0/1 tracks merged by absolute tick,
//! running status, channel-event widths, tempo meta events, and meta/sysex
//! skipping.

use std::collections::VecDeque;
use std::fmt;

const MIDI_DATA_MASK: u8 = 127;
const MIDI_STATUS_BIT: u8 = 128;
const MIDI_EVENT_CLASS_MASK: u8 = 240;
const MIDI_CONTROL_CHANGE_CLASS: u8 = 176;
const MIDI_PROGRAM_CHANGE_CLASS: u8 = 192;
const MIDI_CHANNEL_PRESSURE_CLASS: u8 = 208;
const MIDI_CHANNEL_STATUS_MAX: u8 = 239;
const MIDI_SYSEX: u8 = 240;
const MIDI_SYSEX_ESCAPE: u8 = 247;
const MIDI_META_EVENT: u8 = 255;
const MIDI_META_TEMPO: u8 = 81;
const MIDI_META_END_OF_TRACK: u8 = 47;
const MIDI_SMPTE_DIVISION_BIT: u16 = 32768;

/// Parsed Standard MIDI File timing facts needed by the adaptive sequencer.
/// `cue_times` preserves simultaneous controller-63 duplicates exactly as
/// authored; playback coalesces duplicates at one musical time because one
/// phrase boundary is one logical cue.
#[derive(Debug, Clone, PartialEq)]
pub struct SmfTiming {
    pub division: u16,
    pub cue_ticks: Vec<u32>,
    pub cue_times: Vec<f64>,
    /// Every MIDI event the oracle stream emitter writes into midiStreamOut
    /// buffers, in merged playback order. End-of-track and non-tempo meta
    /// events are absent because the oracle emitter consumes rather than
    /// streams them.
    pub stream_events: Vec<SmfStreamEvent>,
    pub end_tick: u32,
    pub end_time: f64,
}

/// One oracle-streamed MIDI event. Controller 63 is distinguished because it
/// terminates the stream buffer containing it; every other channel event and
/// tempo meta event occupies the same fixed 12-byte stream slot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmfStreamEvent {
    pub tick: u32,
    pub time: f64,
    pub cue: bool,
}

/// Oracle cue-transition timing for one controller-63 event. `time` is the
/// audible musical position; `recognition_time` is the earlier stream-buffer
/// frontier at which the oracle callback tests whether transition mode 2 has
/// a pending row. A cue whose frontier passes while the queue is empty is
/// permanently missed even if a row is queued before the audible cue time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OracleCueTiming {
    pub time: f64,
    pub recognition_time: f64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmfError(pub String);

impl fmt::Display for SmfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SMF parse error: {}", self.0)
    }
}
impl std::error::Error for SmfError {}

fn err(message: impl Into<String>) -> SmfError {
    SmfError(message.into())
}

fn read_be_u16(data: &[u8], offset: usize) -> Result<u16, SmfError> {
    let bytes = data
        .get(offset..offset + 2)
        .ok_or_else(|| err("unexpected end of data"))?;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn read_be_u32(data: &[u8], offset: usize) -> Result<u32, SmfError> {
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| err("unexpected end of data"))?;
    Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_vlq(data: &[u8], position: &mut usize) -> Result<u32, SmfError> {
    let mut value = 0u32;
    for _ in 0..4 {
        let byte = *data
            .get(*position)
            .ok_or_else(|| err("truncated variable-length quantity"))?;
        *position += 1;
        value = (value << 7) | u32::from(byte & MIDI_DATA_MASK);
        if byte & MIDI_STATUS_BIT == 0 {
            return Ok(value);
        }
    }
    Err(err("variable-length quantity exceeds four bytes"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimingEventKind {
    Channel,
    Cue,
    Sysex,
    Tempo(u32),
    EndOfTrack,
}

#[derive(Debug, Clone, Copy)]
struct TimingEvent {
    tick: u32,
    track: usize,
    order: usize,
    kind: TimingEventKind,
}

fn channel_data_len(status: u8) -> usize {
    match status & MIDI_EVENT_CLASS_MASK {
        MIDI_PROGRAM_CHANGE_CLASS | MIDI_CHANNEL_PRESSURE_CLASS => 1,
        _ => 2,
    }
}

fn parse_track_timing(
    data: &[u8],
    track_index: usize,
    events: &mut Vec<TimingEvent>,
) -> Result<u32, SmfError> {
    let mut position = 0usize;
    let mut tick = 0u32;
    let mut running_status = 0u8;
    let mut order = 0usize;
    let mut end_tick = None;

    while position < data.len() {
        let delta = read_vlq(data, &mut position)?;
        tick = tick
            .checked_add(delta)
            .ok_or_else(|| err("track tick overflow"))?;
        let first = *data
            .get(position)
            .ok_or_else(|| err("truncated track event"))?;
        position += 1;

        if first < MIDI_STATUS_BIT {
            if running_status == 0 {
                return Err(err("running status without a preceding channel status"));
            }
            if channel_data_len(running_status) == 2 {
                let _data2 = *data
                    .get(position)
                    .ok_or_else(|| err("truncated running-status event"))?;
                position += 1;
            }
            events.push(TimingEvent {
                tick,
                track: track_index,
                order,
                kind: if running_status & MIDI_EVENT_CLASS_MASK == MIDI_CONTROL_CHANGE_CLASS && first == 63 {
                    TimingEventKind::Cue
                } else {
                    TimingEventKind::Channel
                },
            });
            order += 1;
            continue;
        }

        match first {
            MIDI_STATUS_BIT..=MIDI_CHANNEL_STATUS_MAX => {
                running_status = first;
                let data1 = *data
                    .get(position)
                    .ok_or_else(|| err("truncated channel event"))?;
                position += 1;
                if channel_data_len(first) == 2 {
                    let _data2 = *data
                        .get(position)
                        .ok_or_else(|| err("truncated channel event"))?;
                    position += 1;
                }
                events.push(TimingEvent {
                    tick,
                    track: track_index,
                    order,
                    kind: if first & MIDI_EVENT_CLASS_MASK == MIDI_CONTROL_CHANGE_CLASS && data1 == 63 {
                        TimingEventKind::Cue
                    } else {
                        TimingEventKind::Channel
                    },
                });
                order += 1;
            }
            MIDI_SYSEX | MIDI_SYSEX_ESCAPE => {
                let payload_len = read_vlq(data, &mut position)? as usize;
                if data.len().saturating_sub(position) < payload_len {
                    return Err(err("truncated sysex event"));
                }
                position += payload_len;
                // Stock Comanche Gold music contains no sysex events. The
                // oracle streams long events in a variable-length form; one
                // occupancy slot is the closest fixed-buffer approximation
                // for foreign MIDI input.
                events.push(TimingEvent {
                    tick,
                    track: track_index,
                    order,
                    kind: TimingEventKind::Sysex,
                });
                order += 1;
            }
            MIDI_META_EVENT => {
                let meta_type = *data
                    .get(position)
                    .ok_or_else(|| err("truncated meta event"))?;
                position += 1;
                let payload_len = read_vlq(data, &mut position)? as usize;
                if data.len().saturating_sub(position) < payload_len {
                    return Err(err("truncated meta event data"));
                }
                let meta_data = &data[position..position + payload_len];
                position += payload_len;
                match meta_type {
                    MIDI_META_TEMPO => {
                        if payload_len != 3 {
                            return Err(err("tempo meta event length is not three"));
                        }
                        let tempo = (u32::from(meta_data[0]) << 16)
                            | (u32::from(meta_data[1]) << 8)
                            | u32::from(meta_data[2]);
                        events.push(TimingEvent {
                            tick,
                            track: track_index,
                            order,
                            kind: TimingEventKind::Tempo(tempo),
                        });
                        order += 1;
                    }
                    MIDI_META_END_OF_TRACK => {
                        events.push(TimingEvent {
                            tick,
                            track: track_index,
                            order,
                            kind: TimingEventKind::EndOfTrack,
                        });
                        end_tick = Some(tick);
                        break;
                    }
                    _ => {}
                }
            }
            _ => return Err(err(format!("unsupported MIDI status byte 0x{first:02x}"))),
        }
    }

    end_tick.ok_or_else(|| err("track has no end-of-track meta event"))
}

/// Parse enough SMF structure to reconstruct musical cue and end times.
/// Positive ticks-per-quarter-note divisions are supported; SMPTE divisions
/// are rejected rather than silently mistimed.
pub fn parse_smf_timing(data: &[u8]) -> Result<SmfTiming, SmfError> {
    if data.len() < 14 || &data[0..4] != b"MThd" {
        return Err(err("missing MThd header"));
    }
    let header_len = read_be_u32(data, 4)? as usize;
    if header_len < 6 || data.len() < 8 + header_len {
        return Err(err("truncated MThd header"));
    }
    let format = read_be_u16(data, 8)?;
    if format > 1 {
        return Err(err(format!("unsupported SMF format {format}")));
    }
    let track_count = read_be_u16(data, 10)? as usize;
    let division = read_be_u16(data, 12)?;
    if division == 0 || division & MIDI_SMPTE_DIVISION_BIT != 0 {
        return Err(err("SMPTE time division is not supported"));
    }

    let mut position = 8 + header_len;
    let mut events = Vec::new();
    let mut end_tick = 0u32;
    for track_index in 0..track_count {
        if data.len().saturating_sub(position) < 8 || &data[position..position + 4] != b"MTrk" {
            return Err(err(format!("track {track_index} missing MTrk header")));
        }
        let length = read_be_u32(data, position + 4)? as usize;
        position += 8;
        let end = position
            .checked_add(length)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| err(format!("track {track_index} truncated")))?;
        let track_end = parse_track_timing(&data[position..end], track_index, &mut events)?;
        end_tick = end_tick.max(track_end);
        position = end;
    }

    events.sort_by_key(|event| (event.tick, event.track, event.order));
    let mut tempo_us_per_quarter = 500_000u32;
    let mut current_tick = 0u32;
    let mut current_time = 0.0f64;
    let seconds_per_tick = |tempo: u32, division: u16| tempo as f64 / division as f64 / 1_000_000.0;
    let mut cue_ticks = Vec::new();
    let mut cue_times = Vec::new();
    let mut stream_events = Vec::new();

    for event in &events {
        current_time +=
            f64::from(event.tick - current_tick) * seconds_per_tick(tempo_us_per_quarter, division);
        current_tick = event.tick;
        match event.kind {
            TimingEventKind::Channel | TimingEventKind::Cue | TimingEventKind::Sysex => {
                let cue = event.kind == TimingEventKind::Cue;
                if cue {
                    cue_ticks.push(event.tick);
                    cue_times.push(current_time);
                }
                stream_events.push(SmfStreamEvent {
                    tick: event.tick,
                    time: current_time,
                    cue,
                });
            }
            TimingEventKind::Tempo(tempo) => {
                stream_events.push(SmfStreamEvent {
                    tick: event.tick,
                    time: current_time,
                    cue: false,
                });
                if tempo != 0 {
                    tempo_us_per_quarter = tempo;
                }
            }
            TimingEventKind::EndOfTrack => {}
        }
    }
    current_time += f64::from(end_tick.saturating_sub(current_tick))
        * seconds_per_tick(tempo_us_per_quarter, division);

    // The oracle loader's playback horizon is the merged end tick and its
    // reader uses `end_tick <= next_event_tick`; events exactly on that
    // boundary are never written to the Windows stream. Normally only the
    // end-of-track meta events live there, but the filter is byte-exact for
    // terminal channel/tempo events as well.
    stream_events.retain(|event| event.tick < end_tick);
    cue_ticks = stream_events
        .iter()
        .filter(|event| event.cue)
        .map(|event| event.tick)
        .collect();
    cue_times = stream_events
        .iter()
        .filter(|event| event.cue)
        .map(|event| event.time)
        .collect();

    Ok(SmfTiming {
        division,
        cue_ticks,
        cue_times,
        stream_events,
        end_tick,
        end_time: current_time,
    })
}

/// Oracle stream-buffer geometry. The four normal headers are embedded in
/// 0x440-byte blocks: a 0x40-byte MIDIHDR followed by exactly 0x400 bytes of
/// stream data. The reconstruction/spare header instead starts as one
/// 0x1000-byte allocation and explicitly subtracts its inline MIDIHDR,
/// leaving 0xfc0 data bytes. Every ordinary event consumes 12 bytes and
/// emission stops once fewer than 16 bytes remain.
const ORACLE_NORMAL_BUFFER_DATA_BYTES: usize = 1_024;
const ORACLE_STATE_BUFFER_DATA_BYTES: usize = 4_096 - 64;
const ORACLE_NORMAL_BUFFER_COUNT: usize = 4;

fn stream_buffer_event_capacity(data_bytes: usize) -> usize {
    if data_bytes < 16 {
        0
    } else {
        (data_bytes - 16) / 12 + 1
    }
}

#[derive(Debug, Clone, Copy)]
struct EmissionChunk {
    completion_time: Option<f64>,
    cue_serial: Option<usize>,
    end_of_track: bool,
}

fn emit_stream_chunk(
    events: &[SmfStreamEvent],
    position: &mut usize,
    capacity: usize,
    next_cue_serial: &mut usize,
) -> EmissionChunk {
    let mut written = 0usize;
    let mut completion_time = None;
    let mut cue_serial = None;
    while written < capacity {
        let Some(event) = events.get(*position).copied() else {
            break;
        };
        *position += 1;
        written += 1;
        completion_time = Some(event.time);
        if event.cue {
            cue_serial = Some(*next_cue_serial);
            *next_cue_serial += 1;
            break;
        }
    }
    EmissionChunk {
        completion_time,
        cue_serial,
        // A full buffer cannot ask the merged reader for the event after its
        // final write, so end-of-track is discovered only when emission had
        // room to make that additional read.
        end_of_track: cue_serial.is_none() && written < capacity && *position >= events.len(),
    }
}

#[derive(Debug, Clone, Copy)]
struct QueuedStreamBuffer {
    completion_time: f64,
    capacity: usize,
}

/// Model the oracle MIDI stream frontier for one clip started at tick zero.
/// Four normal buffers are filled before playback behind the zero-length
/// controller-state header; every completion refills that header and appends
/// it to the FIFO. Controller 63 terminates the buffer being filled, but the
/// cue flag is tested only when the next older buffer completes. The returned
/// recognition times therefore belong to the frontier test, not to audible
/// playback. Duplicate controller-63 messages remain distinct because each
/// one terminates a distinct oracle stream buffer.
pub fn oracle_stream_cue_timings(events: &[SmfStreamEvent]) -> Vec<OracleCueTiming> {
    let normal_capacity = stream_buffer_event_capacity(ORACLE_NORMAL_BUFFER_DATA_BYTES);
    let state_capacity = stream_buffer_event_capacity(ORACLE_STATE_BUFFER_DATA_BYTES);
    let cue_count = events.iter().filter(|event| event.cue).count();
    let mut recognition_times = vec![None; cue_count];
    let mut next_cue_serial = 0usize;
    let mut position = 0usize;
    let mut queue = VecDeque::new();

    // The controller-state reconstruction header is submitted first. At a
    // zero restart it contains only zero-delta state reconstruction (usually
    // nothing), so it completes immediately when the stream starts.
    queue.push_back(QueuedStreamBuffer {
        completion_time: 0.0,
        capacity: state_capacity,
    });

    let mut cue_pending = None;
    let mut draining = false;
    for _ in 0..ORACLE_NORMAL_BUFFER_COUNT {
        if draining || cue_pending.is_some() {
            break;
        }
        let chunk = emit_stream_chunk(
            events,
            &mut position,
            normal_capacity,
            &mut next_cue_serial,
        );
        queue.push_back(QueuedStreamBuffer {
            completion_time: chunk.completion_time.unwrap_or(0.0),
            capacity: normal_capacity,
        });
        cue_pending = chunk.cue_serial;
        draining = chunk.end_of_track;
    }

    let mut last_callback_time = 0.0f64;
    let mut guard = 0usize;
    while let Some(buffer) = queue.pop_front() {
        guard += 1;
        if guard > events.len().saturating_mul(2).saturating_add(16) {
            break;
        }
        let now = buffer.completion_time.max(last_callback_time);
        last_callback_time = now;
        if let Some(serial) = cue_pending.take() {
            if let Some(slot) = recognition_times.get_mut(serial) {
                *slot = Some(now);
            }
        }
        if draining {
            continue;
        }
        let chunk = emit_stream_chunk(events, &mut position, buffer.capacity, &mut next_cue_serial);
        queue.push_back(QueuedStreamBuffer {
            completion_time: chunk.completion_time.unwrap_or(now),
            capacity: buffer.capacity,
        });
        cue_pending = chunk.cue_serial;
        draining = chunk.end_of_track;
    }

    let mut recognition_iter = recognition_times.into_iter();
    events
        .iter()
        .filter(|event| event.cue)
        .map(|event| OracleCueTiming {
            time: event.time,
            recognition_time: recognition_iter.next().flatten().unwrap_or(event.time),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vlq(mut value: u32) -> Vec<u8> {
        let mut bytes = vec![(value & 0x7f) as u8];
        value >>= 7;
        while value != 0 {
            bytes.push(((value & 0x7f) | 0x80) as u8);
            value >>= 7;
        }
        bytes.reverse();
        bytes
    }

    fn track(events: &[(u32, &[u8])]) -> Vec<u8> {
        let mut payload = Vec::new();
        for (delta, bytes) in events {
            payload.extend(vlq(*delta));
            payload.extend_from_slice(bytes);
        }
        let mut out = b"MTrk".to_vec();
        out.extend((payload.len() as u32).to_be_bytes());
        out.extend(payload);
        out
    }

    fn smf(format: u16, division: u16, tracks: Vec<Vec<u8>>) -> Vec<u8> {
        let mut out = b"MThd".to_vec();
        out.extend(6u32.to_be_bytes());
        out.extend(format.to_be_bytes());
        out.extend((tracks.len() as u16).to_be_bytes());
        out.extend(division.to_be_bytes());
        for track in tracks {
            out.extend(track);
        }
        out
    }

    fn tempo(us_per_quarter: u32) -> Vec<u8> {
        vec![
            0xff,
            0x51,
            0x03,
            ((us_per_quarter >> 16) & 0xff) as u8,
            ((us_per_quarter >> 8) & 0xff) as u8,
            (us_per_quarter & 0xff) as u8,
        ]
    }

    fn expected_seconds(tick: u32, tempo: u32, division: u16) -> f64 {
        tick as f64 * tempo as f64 / division as f64 / 1_000_000.0
    }

    #[test]
    fn parses_running_status_cues_and_merged_eot() {
        // Synthetic GAFLIGHT-shaped timing: division 240, tempo 508475,
        // duplicate cue at tick 7680, then 13440/17280, EOT 23040.
        let track0 = track(&[(0, &tempo(508_475)), (23_040, &[0xff, 0x2f, 0x00])]);
        let track1 = track(&[
            (0, &[0xf0, 0x02, 0x01, 0x02]),
            (7_680, &[0xb0, 0x3f, 0x01]),
            (0, &[0x3f, 0x02]), // running-status duplicate controller 63
            (5_760, &[0xb1, 0x3f, 0x7f]),
            (3_840, &[0xb2, 0x3f, 0x7f]),
            (5_760, &[0xff, 0x2f, 0x00]),
        ]);
        let timing = parse_smf_timing(&smf(1, 240, vec![track0, track1])).unwrap();
        assert_eq!(timing.division, 240);
        assert_eq!(timing.cue_ticks, vec![7_680, 7_680, 13_440, 17_280]);
        assert_eq!(timing.end_tick, 23_040);
        for (&tick, &time) in timing.cue_ticks.iter().zip(&timing.cue_times) {
            let want = expected_seconds(tick, 508_475, 240);
            assert!(
                (time - want).abs() < 0.000_001,
                "tick {tick}: {time} != {want}"
            );
        }
        let want_end = expected_seconds(23_040, 508_475, 240);
        assert!((timing.end_time - want_end).abs() < 0.000_001);
    }

    #[test]
    fn tempo_map_changes_after_same_tick_events() {
        let track0 = track(&[
            (0, &tempo(500_000)),
            (480, &[0xb0, 0x3f, 0x00]),
            (0, &tempo(250_000)),
            (480, &[0xb0, 0x3f, 0x00]),
            (1, &[0xff, 0x2f, 0x00]),
        ]);
        let timing = parse_smf_timing(&smf(0, 480, vec![track0])).unwrap();
        assert_eq!(timing.cue_ticks, vec![480, 960]);
        assert!((timing.cue_times[0] - 0.5).abs() < 0.000_001);
        assert!((timing.cue_times[1] - 0.75).abs() < 0.000_001);
        let want_end = 0.75 + expected_seconds(1, 250_000, 480);
        assert!((timing.end_time - want_end).abs() < 0.000_001);
    }

    #[test]
    fn oracle_stream_buffer_capacities_include_the_final_12_byte_slot() {
        assert_eq!(stream_buffer_event_capacity(ORACLE_NORMAL_BUFFER_DATA_BYTES), 85);
        assert_eq!(stream_buffer_event_capacity(ORACLE_STATE_BUFFER_DATA_BYTES), 335);
    }

    #[test]
    fn cue_in_initial_fill_is_recognized_when_playback_starts() {
        let events = vec![SmfStreamEvent {
            tick: 20,
            time: 10.0,
            cue: true,
        }];
        let cues = oracle_stream_cue_timings(&events);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].time, 10.0);
        assert_eq!(cues[0].recognition_time, 0.0);
    }

    #[test]
    fn deep_cue_frontier_is_recognized_at_next_older_buffer_completion() {
        let events = (0..760)
            .map(|index| SmfStreamEvent {
                tick: index as u32,
                time: index as f64,
                cue: index == 400,
            })
            .collect::<Vec<_>>();
        let cues = oracle_stream_cue_timings(&events);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].time, 400.0);
        // Four 85-event normal buffers are prefilled at startup. The large
        // reconstruction buffer then emits event 400 behind them, and the
        // cue flag is consumed when the first normal buffer completes.
        assert_eq!(cues[0].recognition_time, 84.0);
    }

    #[test]
    fn oracle_end_horizon_excludes_channel_events_simultaneous_with_eot() {
        let track0 = track(&[
            (0, &[0x90, 60, 100]),
            (480, &[0x80, 60, 64]),
            (0, &[0xff, 0x2f, 0x00]),
        ]);
        let timing = parse_smf_timing(&smf(0, 480, vec![track0])).unwrap();
        assert_eq!(timing.end_tick, 480);
        assert_eq!(timing.stream_events.len(), 1);
        assert_eq!(timing.stream_events[0].tick, 0);
    }

    #[test]
    fn simultaneous_duplicate_cues_have_distinct_stream_frontiers() {
        let events = (0..760)
            .map(|index| SmfStreamEvent {
                tick: index as u32,
                time: if index == 401 { 400.0 } else { index as f64 },
                cue: index == 400 || index == 401,
            })
            .collect::<Vec<_>>();
        let cues = oracle_stream_cue_timings(&events);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].time, 400.0);
        assert_eq!(cues[1].time, 400.0);
        assert_eq!(cues[0].recognition_time, 84.0);
        // The first cue closes the large buffer. The second cue is the first
        // event written into the refill at the first normal completion, and
        // is recognized when the second normal buffer completes.
        assert_eq!(cues[1].recognition_time, 169.0);
    }

    #[test]
    fn rejects_running_status_without_status() {
        let malformed = track(&[(0, &[0x3f, 0x00]), (0, &[0xff, 0x2f, 0x00])]);
        assert!(parse_smf_timing(&smf(0, 240, vec![malformed])).is_err());
    }
}
