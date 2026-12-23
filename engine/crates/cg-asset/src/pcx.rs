//! PCX-variant image decoder - 8-bit paletted images as stored by the game.
//!
//! NovaLogic uses a PCX-derived variant: classic 128-byte header (only the
//! first four bytes `0a 05 01 08` are validated by the oracle's loader),
//! RLE-compressed 8-bit pixel data decoded as a continuous stream of
//! width×height pixels - runs may cross scanlines - followed by ancillary
//! chunks ("CerP" palette chunk; see `docs/specs/compression-spec.md` for the
//! container-level details) and optionally a standard trailing 0x0C+768
//! palette.
//!
//! Empirically established from CGOLD.PFF raw-stored art:
//! - the planes/bytes-per-line header fields carry nonstandard values
//!   (planes=32, bpl=256 regardless of width) and are ignored
//! - the RLE stream for a WxH image decodes exactly W×H pixels and ends
//!   precisely at the "CerP" chunk magic

use std::fmt;

const PCX_MANUFACTURER: u8 = 10;
const PCX_PALETTE_MARKER: u8 = 12;
const PCX_RLE_RUN_MARKER: u8 = 192;
const PCX_RLE_COUNT_MASK: u8 = 63;

#[derive(Debug)]
pub enum PcxError {
    TooShort,
    BadManufacturer(u8),
    BadEncoding(u8),
    UnsupportedBitsPerPixel(u8),
    BadDimensions,
    TruncatedRle,
}

impl fmt::Display for PcxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PcxError::TooShort => write!(f, "file shorter than 128-byte header"),
            PcxError::BadManufacturer(b) => write!(f, "bad manufacturer byte {b:#x}, expected 0x0a"),
            PcxError::BadEncoding(b) => write!(f, "bad encoding {b}, expected 1 (RLE)"),
            PcxError::UnsupportedBitsPerPixel(b) => write!(f, "unsupported bpp {b}, expected 8"),
            PcxError::BadDimensions => write!(f, "bad dimensions (xmax/ymax before xmin/ymin)"),
            PcxError::TruncatedRle => write!(f, "RLE data ends before image is complete"),
        }
    }
}

impl std::error::Error for PcxError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PcxImage {
    pub width: usize,
    pub height: usize,
    /// Row-major palette indices, exactly width×height bytes.
    pub pixels: Vec<u8>,
    /// 256-color RGB palette if a trailing 0x0C+768 block is present.
    pub palette: Option<Box<[[u8; 3]; 256]>>,
    /// Bytes consumed by the RLE stream, measured from offset 128.
    /// Exposed for format validation: in the game's files the byte right
    /// after the stream is the start of ancillary chunks ("CerP").
    pub rle_consumed: usize,
}

pub fn decode(data: &[u8]) -> Result<PcxImage, PcxError> {
    if data.len() < 128 {
        return Err(PcxError::TooShort);
    }
    if data[0] != PCX_MANUFACTURER {
        return Err(PcxError::BadManufacturer(data[0]));
    }
    if data[2] != 1 {
        return Err(PcxError::BadEncoding(data[2]));
    }
    if data[3] != 8 {
        return Err(PcxError::UnsupportedBitsPerPixel(data[3]));
    }
    let u16le = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]) as usize;
    let (xmin, ymin) = (u16le(4), u16le(6));
    let (xmax, ymax) = (u16le(8), u16le(10));
    if xmax < xmin || ymax < ymin {
        return Err(PcxError::BadDimensions);
    }
    let width = xmax - xmin + 1;
    let height = ymax - ymin + 1;

    // Trailing standard palette: last 769 bytes, marker 0x0C + 768 RGB bytes.
    let palette = if data.len() >= 128 + 769 && data[data.len() - 769] == PCX_PALETTE_MARKER {
        let mut pal = [[0u8; 3]; 256];
        for (i, entry) in pal.iter_mut().enumerate() {
            let base = data.len() - 768 + i * 3;
            *entry = [data[base], data[base + 1], data[base + 2]];
        }
        Some(Box::new(pal))
    } else {
        None
    };

    // RLE decode: continuous stream of exactly width×height pixels.
    // Runs are (0xC0|count, value); literal bytes >= 0xC0 are encoded as
    // runs of one.
    let rle_end = if palette.is_some() { data.len() - 769 } else { data.len() };
    let rle = &data[128..rle_end];
    let need = width * height;
    let mut pixels = Vec::with_capacity(need);
    let mut src = 0usize;
    while pixels.len() < need {
        if src >= rle.len() {
            return Err(PcxError::TruncatedRle);
        }
        let b = rle[src];
        src += 1;
        let (count, value) = if b >= PCX_RLE_RUN_MARKER {
            if src >= rle.len() {
                return Err(PcxError::TruncatedRle);
            }
            let v = rle[src];
            src += 1;
            ((b & PCX_RLE_COUNT_MASK) as usize, v)
        } else {
            (1usize, b)
        };
        let remaining = need - pixels.len();
        pixels.extend(std::iter::repeat(value).take(count.min(remaining)));
    }

    Ok(PcxImage { width, height, pixels, palette, rle_consumed: src })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a minimal 8-bit PCX-variant image in memory.
    fn build_pcx(width: usize, height: usize, rle: &[u8], with_palette: bool) -> Vec<u8> {
        let mut out = vec![0u8; 128];
        out[0] = 0x0A;
        out[1] = 5;
        out[2] = 1;
        out[3] = 8;
        out[8..10].copy_from_slice(&(width as u16 - 1).to_le_bytes());
        out[10..12].copy_from_slice(&(height as u16 - 1).to_le_bytes());
        out.extend_from_slice(rle);
        if with_palette {
            out.push(0x0C);
            for i in 0..256u32 {
                out.extend_from_slice(&[i as u8, (i * 2) as u8, (i * 3) as u8]);
            }
        }
        out
    }

    #[test]
    fn decodes_literal_stream() {
        let pcx = build_pcx(4, 2, &[1, 2, 3, 4, 5, 6, 7, 8], true);
        let img = decode(&pcx).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
        assert_eq!(img.pixels, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(img.rle_consumed, 8);
        let pal = img.palette.unwrap();
        assert_eq!(pal[1], [1, 2, 3]);
        assert_eq!(pal[255], [255, 254, 253]);
    }

    #[test]
    fn decodes_rle_runs() {
        // a run of 10×0x42 is encoded as 0xC0|10, 0x42
        let pcx = build_pcx(10, 1, &[0xC0 | 10, 0x42], false);
        let img = decode(&pcx).unwrap();
        assert_eq!(img.pixels, vec![0x42; 10]);
    }

    #[test]
    fn runs_cross_scanlines() {
        // a 6-long run in a 4-wide image spills into the next row - the
        // stream is continuous, not scanline-reset
        let pcx = build_pcx(4, 2, &[0xC0 | 6, 0x07, 1, 2], false);
        let img = decode(&pcx).unwrap();
        assert_eq!(img.pixels, vec![7, 7, 7, 7, 7, 7, 1, 2]);
    }

    #[test]
    fn literal_high_bytes_are_run_encoded() {
        let pcx = build_pcx(2, 1, &[0xC1, 0xFF, 0xC1, 0xC0], false);
        let img = decode(&pcx).unwrap();
        assert_eq!(img.pixels, vec![0xFF, 0xC0]);
    }

    /// Validation against real raw-stored art in CGOLD.PFF: the RLE stream
    /// must consume exactly up to the "CerP" chunk boundary.
    #[test]
    fn real_art_stream_ends_at_crep() {
        use crate::pff::Pff;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        let bytes = pff.extract("3ex_0000.pcx").unwrap().expect("3EX_0000.PCX present");
        let img = decode(&bytes).unwrap();
        assert_eq!((img.width, img.height), (64, 64));
        assert_eq!(img.pixels.len(), 64 * 64);
        let after = 128 + img.rle_consumed;
        assert_eq!(&bytes[after..after + 4], b"CerP",
            "stream ends exactly at the CerP chunk boundary");
    }
}
