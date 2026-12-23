//! Byte-oriented plaintext decoding for oracle mission resource scripts.
//!
//! `.MIS`, `.INF`, `.ORD`, and FONTMGR menu scripts are byte streams rather
//! than Unicode text. ASCII occupies the low range; high bytes index glyphs
//! directly in the retail `.FNT` banks. Mapping every byte to the same Unicode
//! scalar value preserves its identity inside Rust strings, and the renderer's
//! byte-oriented conversion can recover the original glyph index exactly.

/// Decode oracle plaintext without UTF-8 replacement. This is intentionally
/// not a general-purpose text encoding conversion: byte `n` becomes scalar
/// `U+00nn` so every byte round-trips one-for-one through the renderer.
pub fn decode_oracle_text_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| *byte as char).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oracle_text_bytes_round_trip_low_control_and_high_glyph_bytes() {
        let decoded = decode_oracle_text_bytes(&[b'a', b'\r', 0x1c, 0x80, 0xe9]);
        let scalars: Vec<u32> = decoded.chars().map(|ch| ch as u32).collect();
        assert_eq!(scalars, vec![0x61, 0x0d, 0x1c, 0x80, 0xe9]);
    }
}
