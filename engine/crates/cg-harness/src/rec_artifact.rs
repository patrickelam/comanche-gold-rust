//! Recording-artifact input for replay validation.
//!
//! The oracle recorder's native output is the raw `C3rm` byte stream. Captured
//! analysis artifacts may instead carry that stream as zlib-compressed base64
//! in a small JSON metadata envelope. This module accepts either form and
//! keeps optional oracle final-state metadata for comparison.

use std::io::{Read, Write};

/// Oracle state captured at the end of a recording. Values use the oracle's
/// object-position, velocity, angle, and control-array units exactly.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FinalOracleState {
    pub x: i64,
    pub z: i64,
    pub altitude: i64,
    pub vx: i64,
    pub vz: i64,
    pub vy: i64,
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
    pub rotor: i64,
    pub collective_accum: i64,
    pub gear_channel: i64,
    pub stores_channel: i64,
}

#[derive(Debug, Clone)]
pub struct RecArtifact {
    pub data: Vec<u8>,
    pub final_state: Option<FinalOracleState>,
}

fn base64_value(byte: u8) -> Option<u32> {
    match byte {
        b'A'..=b'Z' => Some(u32::from(byte - b'A')),
        b'a'..=b'z' => Some(u32::from(byte - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(byte - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Minimal standard-base64 decoder for the single-line metadata payload.
/// Whitespace is ignored; padding must be well formed.
fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() || clean.len() % 4 != 0 {
        return Err("base64 payload length is not a multiple of four".to_string());
    }
    let mut out = Vec::with_capacity(clean.len() / 4 * 3);
    for (chunk_index, chunk) in clean.chunks(4).enumerate() {
        let last_chunk = chunk_index == clean.len() / 4 - 1;
        let pad = chunk.iter().filter(|&&b| b == b'=').count();
        if pad > 2 || (!last_chunk && pad != 0) {
            return Err("base64 padding is malformed".to_string());
        }
        if pad != 0 && chunk[..4 - pad].iter().any(|&b| b == b'=') {
            return Err("base64 padding appears before the end of a chunk".to_string());
        }
        let mut acc = 0u32;
        for (index, &byte) in chunk.iter().enumerate() {
            let value = if byte == b'=' {
                0
            } else {
                base64_value(byte).ok_or_else(|| format!("invalid base64 byte 0x{byte:02x}"))?
            };
            acc |= value << (18 - index * 6);
        }
        out.push((acc >> 16) as u8);
        if pad < 2 {
            out.push((acc >> 8) as u8);
        }
        if pad < 1 {
            out.push(acc as u8);
        }
    }
    Ok(out)
}

/// Minimal standard-base64 encoder matching the capture-artifact payload format.
fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let acc = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((acc >> 18) & 63) as usize] as char);
        out.push(TABLE[((acc >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((acc >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(acc & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch < ' ' => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
}

fn validate_json_object<'a>(value: &'a str, field: &str) -> Result<&'a str, String> {
    let trimmed = value.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') {
        Ok(trimmed)
    } else {
        Err(format!("{field} must be a JSON object"))
    }
}

/// Optional provenance fields embedded in a compressed recording artifact.
/// JSON values must already be valid JSON objects produced by the caller.
#[derive(Debug, Clone, Copy, Default)]
pub struct RecordingArtifactOptions<'a> {
    pub sha256: Option<&'a str>,
    pub final_state_json: Option<&'a str>,
    pub synthesized_json: Option<&'a str>,
}

/// Encode a canonical raw `C3rm` recording as the JSON/zlib/base64 capture
/// artifact used by the analysis corpus.
pub fn encode_recording_artifact(
    data: &[u8],
    options: RecordingArtifactOptions<'_>,
) -> Result<String, String> {
    let rec = cg_core::OracleRec::parse(data).map_err(|e| e.to_string())?;
    if let Some(sha256) = options.sha256 {
        if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("sha256 must be 64 hexadecimal characters".to_string());
        }
    }
    let final_state_json = options
        .final_state_json
        .map(|value| validate_json_object(value, "final_state_json"))
        .transpose()?;
    let synthesized_json = options
        .synthesized_json
        .map(|value| validate_json_object(value, "synthesized_json"))
        .transpose()?;

    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    encoder
        .write_all(data)
        .map_err(|e| format!("zlib encode: {e}"))?;
    let compressed = encoder.finish().map_err(|e| format!("zlib encode: {e}"))?;
    let payload = encode_base64(&compressed);

    let mut out = String::from("{\"format\":\"comanche-gold-rec-zlib-base64\",\"mission\":");
    push_json_string(&mut out, &String::from_utf8_lossy(&rec.mission_token));
    out.push_str(",\"raw_len\":");
    out.push_str(&data.len().to_string());
    out.push_str(",\"frames\":");
    out.push_str(&rec.frames.len().to_string());
    out.push_str(",\"frame_rate_hz\":5,\"sim_ticks_per_frame\":12");
    if let Some(sha256) = options.sha256 {
        out.push_str(",\"sha256\":");
        push_json_string(&mut out, sha256);
    }
    out.push_str(",\"zlib_base64\":");
    push_json_string(&mut out, &payload);
    if let Some(final_state_json) = final_state_json {
        out.push_str(",\"final_state\":");
        out.push_str(final_state_json);
    }
    if let Some(synthesized_json) = synthesized_json {
        out.push_str(",\"synthesized\":");
        out.push_str(synthesized_json);
    }
    out.push('}');
    Ok(out)
}

fn extract_json_string<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let key_pattern = format!("\"{key}\"");
    let key_at = text.find(&key_pattern)? + key_pattern.len();
    let rest = text.get(key_at..)?;
    let colon = rest.find(':')?;
    let after_colon = rest.get(colon + 1..)?;
    let quote = after_colon.find('"')?;
    let value_start = quote + 1;
    let value = after_colon.get(value_start..)?;
    let end = value.find('"')?;
    value.get(..end)
}

fn extract_json_i64_in_flat_object(text: &str, object_key: &str, field: &str) -> Option<i64> {
    let object = if object_key.is_empty() {
        text
    } else {
        let object_pattern = format!("\"{object_key}\"");
        let object_at = text.find(&object_pattern)? + object_pattern.len();
        let object_tail = text.get(object_at..)?;
        let object_end = object_tail.find('}')?;
        object_tail.get(..object_end)?
    };
    let field_pattern = format!("\"{field}\"");
    let field_at = object.find(&field_pattern)? + field_pattern.len();
    let tail = object.get(field_at..)?;
    let colon = tail.find(':')?;
    let after_colon = tail.get(colon + 1..)?;
    let number_offset = after_colon
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit() || *c == '-')?
        .0;
    let number_tail = after_colon.get(number_offset..)?;
    let digit_start = usize::from(number_tail.starts_with('-'));
    let digit_len = number_tail
        .get(digit_start..)?
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(number_tail.len() - digit_start);
    if digit_len == 0 {
        return None;
    }
    number_tail.get(..digit_start + digit_len)?.parse().ok()
}

fn parse_final_state(text: &str) -> Option<FinalOracleState> {
    Some(FinalOracleState {
        x: extract_json_i64_in_flat_object(text, "final_state", "x")?,
        z: extract_json_i64_in_flat_object(text, "final_state", "z")?,
        altitude: extract_json_i64_in_flat_object(text, "final_state", "altitude")?,
        vx: extract_json_i64_in_flat_object(text, "final_state", "vx")?,
        vz: extract_json_i64_in_flat_object(text, "final_state", "vz")?,
        vy: extract_json_i64_in_flat_object(text, "final_state", "vy")?,
        yaw: extract_json_i64_in_flat_object(text, "final_state", "yaw")? as u32,
        pitch: extract_json_i64_in_flat_object(text, "final_state", "pitch")? as u32,
        roll: extract_json_i64_in_flat_object(text, "final_state", "roll")? as u32,
        rotor: extract_json_i64_in_flat_object(text, "final_state", "rotor")?,
        collective_accum: extract_json_i64_in_flat_object(text, "final_state", "collective_accum")?,
        gear_channel: extract_json_i64_in_flat_object(text, "final_state", "gear_channel")?,
        stores_channel: extract_json_i64_in_flat_object(text, "final_state", "stores_channel")?,
    })
}

/// Read either a raw `.REC` byte stream or the JSON/zlib/base64 capture
/// artifact used by the analysis directory.
pub fn read_recording_artifact(path: &std::path::Path) -> Result<RecArtifact, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if bytes.starts_with(b"C3rm") {
        return Ok(RecArtifact {
            data: bytes,
            final_state: None,
        });
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "recording is neither raw C3rm nor UTF-8 JSON".to_string())?;
    let payload = extract_json_string(&text, "zlib_base64")
        .ok_or_else(|| "recording JSON has no zlib_base64 string".to_string())?;
    let compressed = decode_base64(payload)?;
    let mut data = Vec::new();
    flate2::read::ZlibDecoder::new(compressed.as_slice())
        .read_to_end(&mut data)
        .map_err(|e| format!("zlib decode: {e}"))?;
    if let Some(expected) = extract_json_i64_in_flat_object(&text, "", "raw_len") {
        if expected >= 0 && expected as usize != data.len() {
            return Err(format!(
                "recording decoded to {} bytes, metadata says {expected}",
                data.len()
            ));
        }
    }
    if !data.starts_with(b"C3rm") {
        return Err("decoded recording does not start with C3rm".to_string());
    }
    Ok(RecArtifact {
        data,
        final_state: parse_final_state(&text),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn base64_decode_handles_padding_and_whitespace() {
        assert_eq!(decode_base64("AAAA").unwrap(), [0, 0, 0]);
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("SGV sbG8h").unwrap(), b"Hello!");
        assert!(decode_base64("SGVsbG8").is_err());
        assert!(decode_base64("####").is_err());
    }

    #[test]
    fn json_string_extraction_reads_plain_metadata_field() {
        let text = "{\n  \"zlib_base64\": \"abc+/=\",\n  \"raw_len\": 8\n}";
        assert_eq!(extract_json_string(text, "zlib_base64"), Some("abc+/="));
        assert_eq!(
            extract_json_i64_in_flat_object(text, "", "raw_len"),
            Some(8)
        );
    }

    #[test]
    fn final_state_parser_reads_signed_numbers() {
        let text = r#"{"final_state":{"x":-12,"z":34,"altitude":56,"vx":1,"vz":-2,"vy":3,"yaw":4000000000,"pitch":5,"roll":6,"rotor":7,"collective_accum":8,"gear_channel":9,"stores_channel":10}}"#;
        let state = parse_final_state(text).unwrap();
        assert_eq!(state.x, -12);
        assert_eq!(state.yaw, 4_000_000_000);
        assert_eq!(state.stores_channel, 10);
    }

    #[test]
    fn zlib_round_trip_shape() {
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(b"C3rmC1M1").unwrap();
        let compressed = encoder.finish().unwrap();
        let mut data = Vec::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice())
            .read_to_end(&mut data)
            .unwrap();
        assert_eq!(data, b"C3rmC1M1");
    }

    #[test]
    fn artifact_encoder_round_trips_payload_and_embeds_provenance() {
        let mut raw = b"C3rmc1m1".to_vec();
        raw.extend_from_slice(&[0; 9]);
        let final_state = r#"{"x":1,"z":2,"altitude":3,"vx":4,"vz":5,"vy":6,"yaw":7,"pitch":8,"roll":9,"rotor":10,"collective_accum":11,"gear_channel":12,"stores_channel":13}"#;
        let artifact = encode_recording_artifact(
            &raw,
            RecordingArtifactOptions {
                sha256: Some(&"a".repeat(64)),
                final_state_json: Some(final_state),
                synthesized_json: Some(r#"{"source":"test"}"#),
            },
        )
        .unwrap();
        assert!(artifact.contains("\"mission\":\"c1m1\""));
        assert!(artifact.contains("\"raw_len\":17"));
        assert!(artifact.contains("\"frames\":1"));
        assert!(artifact.contains("\"sha256\":\"aaaa"));
        assert!(artifact.contains("\"final_state\":{\"x\":1"));
        assert!(artifact.contains("\"synthesized\":{\"source\":\"test\"}"));

        let payload = extract_json_string(&artifact, "zlib_base64").unwrap();
        let compressed = decode_base64(payload).unwrap();
        let mut decoded = Vec::new();
        flate2::read::ZlibDecoder::new(compressed.as_slice())
            .read_to_end(&mut decoded)
            .unwrap();
        assert_eq!(decoded, raw);
        assert_eq!(parse_final_state(&artifact).unwrap().stores_channel, 13);
    }

    #[test]
    fn artifact_encoder_rejects_malformed_metadata_and_recording() {
        let mut raw = b"C3rmc1m1".to_vec();
        raw.extend_from_slice(&[0; 9]);
        assert!(encode_recording_artifact(
            &raw,
            RecordingArtifactOptions {
                sha256: Some("not-a-hash"),
                ..RecordingArtifactOptions::default()
            },
        )
        .is_err());
        assert!(encode_recording_artifact(
            &raw,
            RecordingArtifactOptions {
                final_state_json: Some("[]"),
                ..RecordingArtifactOptions::default()
            },
        )
        .is_err());
        assert!(
            encode_recording_artifact(b"not a recording", RecordingArtifactOptions::default())
                .is_err()
        );
    }
}
