//! LZP1 image container: palette plus 13-bit LZW-compressed pixels.
//!
//! Spec: `docs/specs/compression-spec.md`. Layout:
//!
//! ```text
//! +0x000  char[4]    "LZP1"
//! +0x004  u32        width
//! +0x008  u32        height
//! +0x00c  u8[768]    palette: 256 x RGB
//! +0x30c  optional "CerP" + u32[256] palette importance weights
//! +0x30c/+0x710  LZW pixel stream (depends on CerP presence)
//! ```
//!
//! Decompresses directly to row-major 8-bit palette indices - no nested
//! PCX or KLC1 layer.

use crate::lzw;
use std::fmt;

const MAGIC: &[u8; 4] = b"LZP1";
const CERP: &[u8; 4] = b"CerP";
const HEADER_LEN: usize = 780;
const CERP_LEN: usize = 1028;

#[derive(Debug)]
pub enum Lzp1Error {
    TooShort,
    BadMagic,
    ZeroDimensions,
    Lzw(lzw::LzwError),
    /// Decoded pixel count does not match width×height.
    SizeMismatch { expected: usize, got: usize },
}

impl fmt::Display for Lzp1Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Lzp1Error::TooShort => write!(f, "input shorter than LZP1 header"),
            Lzp1Error::BadMagic => write!(f, "bad magic, expected LZP1"),
            Lzp1Error::ZeroDimensions => write!(f, "zero width or height"),
            Lzp1Error::Lzw(e) => write!(f, "lzw error: {e}"),
            Lzp1Error::SizeMismatch { expected, got } => {
                write!(f, "decoded {got} pixels, expected {expected}")
            }
        }
    }
}

impl std::error::Error for Lzp1Error {}

impl From<lzw::LzwError> for Lzp1Error {
    fn from(e: lzw::LzwError) -> Self {
        Lzp1Error::Lzw(e)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lzp1Image {
    pub width: usize,
    pub height: usize,
    /// Row-major palette indices, exactly width×height bytes.
    pub pixels: Vec<u8>,
    /// 256-color RGB palette from the container header.
    pub palette: Box<[[u8; 3]; 256]>,
    /// CerP palette-importance weights when present. Opaque per spec -
    /// not guaranteed to sum to the pixel count.
    pub palette_weights: Option<Box<[u32; 256]>>,
}

pub fn decode(data: &[u8]) -> Result<Lzp1Image, Lzp1Error> {
    if data.len() < HEADER_LEN {
        return Err(Lzp1Error::TooShort);
    }
    if &data[0..4] != MAGIC {
        return Err(Lzp1Error::BadMagic);
    }
    let width = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let height = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    if width == 0 || height == 0 {
        return Err(Lzp1Error::ZeroDimensions);
    }

    let mut palette = [[0u8; 3]; 256];
    for (i, entry) in palette.iter_mut().enumerate() {
        let base = 12 + i * 3;
        *entry = [data[base], data[base + 1], data[base + 2]];
    }

    let has_cerp = data.len() >= HEADER_LEN + CERP_LEN && &data[HEADER_LEN..HEADER_LEN + 4] == CERP;
    let (palette_weights, payload_offset) = if has_cerp {
        let mut weights = [0u32; 256];
        for (i, w) in weights.iter_mut().enumerate() {
            let base = HEADER_LEN + 4 + i * 4;
            *w = u32::from_le_bytes(data[base..base + 4].try_into().unwrap());
        }
        (Some(Box::new(weights)), HEADER_LEN + CERP_LEN)
    } else {
        (None, HEADER_LEN)
    };

    if data.len() < payload_offset {
        return Err(Lzp1Error::TooShort);
    }
    let expected = width * height;
    let pixels = lzw::decode(&data[payload_offset..], expected)?;
    if pixels.len() != expected {
        return Err(Lzp1Error::SizeMismatch { expected, got: pixels.len() });
    }

    Ok(Lzp1Image {
        width,
        height,
        pixels,
        palette: Box::new(palette),
        palette_weights,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pff::Pff;

    /// Full end-to-end validation: decode the real 1024×1024 terrain images
    /// from CGOLD.PFF. Beyond exact size, terrain data has strong statistical
    /// structure - a wrong bit order or width-growth rule produces noise,
    /// while correct decode produces smooth, slowly-varying data.
    #[test]
    fn decodes_real_terrain_trio() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        // Golden vectors: pixel values at fixed positions from the verified
        // correct decode (validated visually - coherent terrain texture and
        // smooth heightfield). Bit-exact regression anchors: any error in bit
        // order, width growth or dictionary semantics desynchronizes the
        // stream and scrambles everything downstream.
        let goldens: &[(&str, &[(usize, u8)])] = &[
            ("mp01_c.pcx", &[(0, 3), (1, 13), (2, 1), (7, 107), (8, 108), (1023, 3),
                             (1024, 2), (2048, 5), (123456, 8), (524288, 4), (1048575, 61)]),
            ("mp01_d.pcx", &[(0, 77), (1, 78), (2, 77), (7, 74), (8, 72), (1023, 80),
                             (1024, 77), (2048, 78), (123456, 4), (524288, 10), (1048575, 12)]),
            ("mp01_m.pcx", &[(0, 57), (1, 51), (2, 12), (7, 26), (8, 63), (1023, 14),
                             (1024, 17), (2048, 40), (123456, 60), (524288, 61), (1048575, 56)]),
        ];
        for (name, spots) in goldens {
            let bytes = pff.extract(name).unwrap().expect(name);
            let img = decode(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!((img.width, img.height), (1024, 1024), "{name} dimensions");
            assert_eq!(img.pixels.len(), 1024 * 1024, "{name} pixel count");
            assert!(img.palette_weights.is_some(), "{name} carries CerP weights");
            for &(pos, want) in spots.iter() {
                assert_eq!(img.pixels[pos], want, "{name} pixel at {pos}");
            }
        }
    }

    #[test]
    fn elevation_map_is_smooth() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        let bytes = pff.extract("mp01_d.pcx").unwrap().expect("mp01_d.pcx");
        let img = decode(&bytes).unwrap();
        // elevation: adjacent deltas should be small almost everywhere
        let mut small_deltas = 0usize;
        let mut total = 0usize;
        for row in 0..1024 {
            let base = row * 1024;
            for col in 1..1024 {
                total += 1;
                let d = (img.pixels[base + col] as i32 - img.pixels[base + col - 1] as i32).abs();
                if d <= 2 {
                    small_deltas += 1;
                }
            }
        }
        let rate = small_deltas as f64 / total as f64;
        assert!(rate > 0.8, "elevation smoothness {rate:.2} too low");
    }
}
