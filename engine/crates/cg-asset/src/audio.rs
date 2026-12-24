//! PCM audio asset decoding: `.KDA` native samples and RIFF `.WAV` members.
//!
//! This is the presentation-independent half of game audio: bytes in,
//! decoded samples out, no output device or mixer state. Servers and
//! headless hosts use it for deterministic duration measurement; the
//! client additionally feeds the decoded samples to its playback stack.

fn read_u32le(data: &[u8], off: usize) -> Option<u32> {
    data.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u16le(data: &[u8], off: usize) -> Option<u16> {
    data.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// Convert unsigned 8-bit PCM (centre 0x80) to f32 samples.
fn pcm8_to_f32(data: &[u8]) -> Vec<f32> {
    data.iter().map(|&b| (b as f32 - 128.0) / 128.0).collect()
}

/// Decoded mono/stereo PCM as f32 samples with channel count and rate.
#[derive(Clone)]
pub struct DecodedSample {
    pub samples: Vec<f32>,
    pub channels: u16,
    pub rate: u32,
}

/// Decode a `.KDA` native sample payload. Layout per the spec: `SAMP`
/// magic, u32 payload length at +0x04, rate-shift byte at +0x0e, payload
/// unsigned 8-bit mono PCM at +0x10.
pub fn decode_kda(data: &[u8]) -> Option<DecodedSample> {
    if data.len() < 16 || &data[0..4] != b"SAMP" {
        return None;
    }
    let payload_len = read_u32le(data, 4)? as usize;
    let rate_shift = data[14] as u32;
    // Rate shift class: shift 1 ↔ 22050 Hz, shift 3 ↔ one eighth of
    // 44100 Hz - i.e. the source rate is 44100 >> shift.
    let rate = 44100u32.checked_shr(rate_shift).unwrap_or(22050);
    let end = 16usize.checked_add(payload_len)?.min(data.len());
    if end <= 16 {
        return None;
    }
    Some(DecodedSample {
        samples: pcm8_to_f32(&data[16..end]),
        channels: 1,
        rate: rate.max(1),
    })
}

/// Decode a RIFF WAVE member, walking chunks for `fmt ` and `data`.
/// Supports PCM format 1, 8-bit mono or stereo - the stock frontend and
/// effect asset population. 8-bit PCM is unsigned with centre 0x80.
pub fn decode_wav(data: &[u8]) -> Option<DecodedSample> {
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }
    let mut cursor = 12usize;
    let mut format: Option<(u16, u16, u32, u16)> = None; // (tag, channels, rate, bits)
    let mut payload: Option<&[u8]> = None;
    // The oracle's RIFF loader walks up to four chunks looking for fmt/data.
    for _ in 0..8 {
        if cursor + 8 > data.len() {
            break;
        }
        let id = &data[cursor..cursor + 4];
        let len = read_u32le(data, cursor + 4)? as usize;
        let body_start = cursor + 8;
        let body_end = body_start.saturating_add(len).min(data.len());
        match id {
            b"fmt " => {
                let tag = read_u16le(data, body_start)?;
                let channels = read_u16le(data, body_start + 2)?;
                let rate = read_u32le(data, body_start + 4)?;
                let bits = read_u16le(data, body_start + 14).unwrap_or(8);
                format = Some((tag, channels, rate, bits));
            }
            b"data" => {
                payload = Some(&data[body_start..body_end]);
            }
            _ => {}
        }
        if format.is_some() && payload.is_some() {
            break;
        }
        // RIFF chunks are word-aligned.
        cursor = body_start + len + (len & 1);
    }
    let (tag, channels, rate, bits) = format?;
    let payload = payload?;
    if tag != 1 || bits != 8 || !(1..=2).contains(&channels) {
        return None;
    }
    Some(DecodedSample {
        samples: pcm8_to_f32(payload),
        channels,
        rate,
    })
}

/// Deterministic duration in fixed 60 Hz sim ticks for one decodable asset,
/// the replay/headless counterpart of wall-clock playback duration: it
/// depends only on asset bytes, never on host audio-device state.
pub fn duration_ticks(data: &[u8]) -> Option<i64> {
    let decoded = decode_kda(data).or_else(|| decode_wav(data))?;
    let frames = decoded.samples.len() as u64 / u64::from(decoded.channels.max(1));
    let ticks = (frames as f64 / f64::from(decoded.rate) * 60.0).ceil() as i64;
    Some(ticks.max(1))
}
