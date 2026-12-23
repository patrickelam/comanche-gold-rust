//! Bit-exact LZW decoder for the game's compressed images.
//!
//! Spec: `docs/specs/compression-spec.md`. Parameters: LSB-first bitstream,
//! clear code 0x100, end code 0x101, first dictionary entry 0x102,
//! initial width 9 growing to a maximum of 13 bits, dictionary entries
//! of u16 prefix + u8 suffix.
//!
//! This is an independent implementation written against the specification;
//! the oracle's zero-initialized-state artifacts for invalid streams are
//! deliberately not reproduced - invalid input is an error instead.

use std::fmt;

#[derive(Debug)]
pub enum LzwError {
    /// The bitstream ended before the expected output length was produced.
    Truncated,
    /// A code referenced a dictionary entry that does not exist yet
    /// (beyond the one-past-end KwKwK case).
    BadCode(u16),
    /// The dictionary filled all 8192 entries without a clear code.
    TableFull,
    /// The stream did not begin with a clear code.
    MissingInitialClear,
}

impl fmt::Display for LzwError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LzwError::Truncated => write!(f, "bitstream truncated before output complete"),
            LzwError::BadCode(c) => write!(f, "invalid dictionary code {c:#x}"),
            LzwError::TableFull => write!(f, "dictionary full without clear code"),
            LzwError::MissingInitialClear => write!(f, "stream does not begin with clear code"),
        }
    }
}

impl std::error::Error for LzwError {}

const CLEAR: u16 = 256;
const END: u16 = 257;
const FIRST_ENTRY: u16 = 258;
const MAX_ENTRIES: usize = 8192;

struct BitReader<'a> {
    input: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    /// Read `width` bits, LSB-first within each byte, first bit read being
    /// bit 0 of the code. Returns None when the stream is exhausted.
    fn read_code(&mut self, width: u32) -> Option<u16> {
        let mut code = 0u16;
        for i in 0..width {
            let byte = *self.input.get(self.bit_pos / 8)?;
            let bit = (byte >> (self.bit_pos % 8)) & 1;
            code |= (bit as u16) << i;
            self.bit_pos += 1;
        }
        Some(code)
    }
}

/// Decode an LZW stream, producing exactly `expected_len` bytes or stopping
/// at the end code, whichever comes first - matching oracle semantics where
/// the outer loop is bounded by output size even without an end code.
///
/// Returns the decoded bytes; the length may be short of `expected_len` if
/// an end code intervened (not an error at this layer, per spec).
pub fn decode(input: &[u8], expected_len: usize) -> Result<Vec<u8>, LzwError> {
    let mut out = Vec::with_capacity(expected_len);
    let mut reader = BitReader { input, bit_pos: 0 };

    let mut width = 9u32;
    let mut threshold = 512u16;
    let mut next_code = FIRST_ENTRY;
    let mut old_code = 0u16;
    let mut old_first = 0u8;

    let mut prefix = [0u16; MAX_ENTRIES];
    let mut suffix = [0u8; MAX_ENTRIES];

    let mut first_code_read = false;

    while out.len() < expected_len {
        let Some(code) = reader.read_code(width) else {
            return Err(LzwError::Truncated);
        };

        if !first_code_read {
            first_code_read = true;
            if code != CLEAR {
                return Err(LzwError::MissingInitialClear);
            }
        }

        if code == END {
            break;
        }

        if code == CLEAR {
            width = 9;
            threshold = 512;
            next_code = FIRST_ENTRY;

            // The clear path unconditionally consumes and emits the following
            // code as one literal byte, without re-testing for CLEAR/END.
            let Some(first_code) = reader.read_code(width) else {
                return Err(LzwError::Truncated);
            };
            let value = first_code as u8;
            out.push(value);
            old_code = first_code;
            old_first = value;
            continue;
        }

        // Decode the current phrase into a reversal stack. The KwKwK case
        // (code == next_code) takes the >= comparison per spec.
        let original_code = code;
        let mut stack: Vec<u8> = Vec::new();
        let mut walk = code;

        if code >= next_code {
            if code > next_code {
                return Err(LzwError::BadCode(code));
            }
            stack.push(old_first);
            walk = old_code;
        }

        while walk > u8::MAX as u16 {
            if walk as usize >= MAX_ENTRIES {
                return Err(LzwError::BadCode(walk));
            }
            stack.push(suffix[walk as usize]);
            walk = prefix[walk as usize];
        }

        let first = walk as u8;
        out.push(first);
        while let Some(v) = stack.pop() {
            if out.len() >= expected_len {
                break;
            }
            out.push(v);
        }

        // Append previous_phrase + first_byte_of_current_phrase.
        if (next_code as usize) >= MAX_ENTRIES {
            return Err(LzwError::TableFull);
        }
        prefix[next_code as usize] = old_code;
        suffix[next_code as usize] = first;
        next_code += 1;

        old_code = original_code;
        old_first = first;

        if next_code >= threshold && width < 13 {
            width += 1;
            threshold <<= 1;
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pack codes LSB-first at the given widths - test encoder mirroring
    /// the spec's bit order. Widths per code supplied explicitly since
    /// correct width tracking is part of what we're testing.
    fn pack_codes(codes: &[(u16, u32)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut bit_pos = 0usize;
        for &(code, width) in codes {
            for i in 0..width {
                let bit = (code >> i) & 1;
                if bit_pos / 8 == out.len() {
                    out.push(0u8);
                }
                if bit == 1 {
                    let last = out.len() - 1;
                    out[last] |= 1 << (bit_pos % 8);
                }
                bit_pos += 1;
            }
        }
        out
    }

    #[test]
    fn spec_test_vector_first_pixels() {
        // The spec's vector from the real MP01_C.PCX payload: first bytes of
        // the genuine stream decode through clear + literals + dictionary
        // expansion to a known pixel sequence.
        let payload: &[u8] = &[
            0x00, 0x07, 0x34, 0x08, 0x30, 0x00, 0x41, 0x80, 0x06, 0x6b, 0xd8, 0xc8, 0x61, 0x91,
            0x69, 0xdb,
        ];
        // the spec validates the first eleven pixels - 06b/06c are literal
        // bytes, not dictionary references (see docs/specs/compression-spec.md)
        let result = decode(payload, 11);
        match result {
            Ok(out) => assert_eq!(
                out[..11],
                [0x03, 0x0d, 0x01, 0x03, 0x08, 0x01, 0x0d, 0x6b, 0x6c, 0x72, 0x2c]
            ),
            Err(LzwError::Truncated) => panic!("vector too short to validate the prefix"),
            Err(e) => panic!("unexpected error: {e}"),
        }
    }

    #[test]
    fn roundtrip_literals() {
        // clear, then literals 1,2,3 then end - all 9-bit codes
        let stream = pack_codes(&[
            (CLEAR, 9),
            (1, 9),
            (2, 9),
            (3, 9),
            (END, 9),
        ]);
        let out = decode(&stream, 10).unwrap();
        // clear consumes+emits the first literal itself; then 2 and 3 follow
        assert!(out.len() >= 3);
        assert_eq!(&out[..3], &[1, 2, 3]);
    }

    #[test]
    fn rejects_missing_initial_clear() {
        let stream = pack_codes(&[(0x41, 9), (0x42, 9)]);
        assert!(matches!(
            decode(&stream, 4),
            Err(LzwError::MissingInitialClear)
        ));
    }

    #[test]
    fn dictionary_expansion_roundtrip() {
        // After clear emits 'A', input 'B': entry 0x102 = "AB".
        // Then KwKwK case or later reference to 0x102 expands to A,B.
        // Sequence: clear, A, B, then code 0x102 (emits AB), then end.
        let stream = pack_codes(&[
            (CLEAR, 9),
            (0x41, 9),
            (0x42, 9),
            (0x102, 9),
            (END, 9),
        ]);
        let out = decode(&stream, 10).unwrap();
        assert_eq!(&out[..4], &[0x41, 0x42, 0x41, 0x42]);
    }
}
