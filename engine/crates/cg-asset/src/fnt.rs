//! FNT1 bitmap font parser.
//!
//! FNT1 files contain a fixed 256-entry glyph directory. A directory entry
//! stores the glyph width in its low byte and the glyph data offset in the
//! upper 24 bits. Glyph data consists of a vertical row offset, a row count,
//! then a continuous least-significant-bit-first pixel stream in row-major
//! order. The header type byte is the stream bit depth: type 1 is 1 bpp,
//! type 2 is 2 bpp, and type 4 is 4 bpp. Pixel value zero is transparent.
//!
//! Header byte 5 is the glyph-cell height, byte 6 is additional horizontal
//! spacing after each defined glyph, and byte 7 is the distance from the
//! oracle's baseline-like text coordinate to the top of the glyph cell. Line
//! advancement in the oracle painter is cell height plus one. Blank glyphs
//! (including space in
//! the observed files) are represented by normal nonzero-width directory
//! entries whose bitmap row count is zero. Undefined entries have width zero
//! and no advance.

use std::fmt;

const MAGIC: &[u8; 4] = b"FNT1";
const GLYPH_COUNT: usize = 256;
const TABLE_OFFSET: usize = 8;
const TABLE_SIZE: usize = GLYPH_COUNT * 4;

#[derive(Debug)]
pub enum FntError {
    TooShort,
    BadMagic([u8; 4]),
    UnsupportedBitDepth(u8),
    GlyphOffsetOutOfBounds { code: usize, offset: usize },
    GlyphDataTruncated { code: usize, needed: usize, available: usize },
}

impl fmt::Display for FntError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FntError::TooShort => write!(f, "file shorter than the FNT1 glyph directory"),
            FntError::BadMagic(m) => write!(
                f,
                "bad magic {:?}, expected FNT1",
                String::from_utf8_lossy(m)
            ),
            FntError::UnsupportedBitDepth(v) => {
                write!(f, "unsupported font bit depth {v}; expected 1, 2, or 4")
            }
            FntError::GlyphOffsetOutOfBounds { code, offset } => write!(
                f,
                "glyph {code} data offset {offset:#x} is outside the file"
            ),
            FntError::GlyphDataTruncated { code, needed, available } => write!(
                f,
                "glyph {code} needs {needed} data bytes but only {available} remain"
            ),
        }
    }
}

impl std::error::Error for FntError {}

/// One decoded glyph. Pixels are row-major, one decoded pixel value per byte.
/// Zero is transparent; nonzero values are the source intensity/control value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FntGlyph {
    /// Width in pixels, copied from the low byte of the directory entry.
    pub width: u8,
    /// Rows of padding from the top of the text line to the first bitmap row.
    pub y_offset: u8,
    /// Number of bitmap rows stored for this glyph.
    pub rows: u8,
    /// Byte offset of this glyph's y-offset/rows/bitmap payload in the FNT1 file.
    pub data_offset: usize,
    /// Number of packed bitmap bytes after the two-byte y-offset/rows prefix.
    pub bitmap_len: usize,
    /// Row-major decoded pixels, exactly width×rows entries.
    pub pixels: Vec<u8>,
}

impl FntGlyph {
    pub fn pixel(&self, x: usize, y: usize) -> u8 {
        if x >= self.width as usize || y >= self.rows as usize {
            return 0;
        }
        self.pixels[y * self.width as usize + x]
    }
}

/// A decoded FNT1 font.
#[derive(Debug, Clone)]
pub struct FntFont {
    /// Original type byte. In observed FNT1 files this is also the bitmap
    /// bit depth (1, 2, or 4 bits per pixel).
    pub font_type: u8,
    /// Height of one glyph cell/text line in pixels.
    pub cell_height: u8,
    /// Extra horizontal spacing appended after each defined glyph.
    pub horizontal_spacing: u8,
    /// Distance from the oracle's text baseline/reference row up to the top
    /// of the glyph cell. The layout engine stores the baseline-like coordinate
    /// and subtracts this value to find the first cell row.
    pub baseline_offset: u8,
    glyphs: Box<[Option<FntGlyph>; GLYPH_COUNT]>,
}

impl FntFont {
    /// Bits per source pixel. This is the same value as `font_type` in the
    /// observed font files.
    pub fn bits_per_pixel(&self) -> u8 {
        self.font_type
    }

    pub fn glyph(&self, ch: u8) -> Option<&FntGlyph> {
        self.glyphs[ch as usize].as_ref()
    }

    /// Number of directory entries with a nonzero width.
    pub fn defined_glyph_count(&self) -> usize {
        self.glyphs.iter().filter(|g| g.is_some()).count()
    }

    /// Width of one character position. Undefined positions have zero width
    /// and therefore zero advance; blank characters such as space normally
    /// carry their advance in a defined glyph entry with zero bitmap rows.
    pub fn advance_width(&self, ch: u8) -> i32 {
        self.glyph(ch)
            .map(|g| i32::from(g.width) + i32::from(self.horizontal_spacing))
            .unwrap_or(0)
    }

    /// Vertical distance between the origins of consecutive text lines. The
    /// oracle painter uses one row of fixed leading in addition to the cell
    /// height; header byte 6 is horizontal spacing rather than leading.
    pub fn line_advance(&self) -> i32 {
        i32::from(self.cell_height) + 1
    }

    /// Convert the oracle's baseline-like text coordinate to the top row of
    /// the glyph cell used by the bitmap painter.
    pub fn cell_top_for_baseline(&self, baseline_y: i32) -> i32 {
        baseline_y - i32::from(self.baseline_offset)
    }
}

fn decode_pixels(bitmap: &[u8], width: usize, rows: usize, bits_per_pixel: u8) -> Vec<u8> {
    let count = width * rows;
    let mask = (1u8 << bits_per_pixel) - 1;
    let mut pixels = Vec::with_capacity(count);
    for index in 0..count {
        let bit = index * bits_per_pixel as usize;
        pixels.push((bitmap[bit / 8] >> (bit % 8)) & mask);
    }
    pixels
}

/// Parse and eagerly decode an FNT1 font.
pub fn parse(data: &[u8]) -> Result<FntFont, FntError> {
    if data.len() < TABLE_OFFSET + TABLE_SIZE {
        return Err(FntError::TooShort);
    }
    let magic: [u8; 4] = data[0..4].try_into().unwrap();
    if &magic != MAGIC {
        return Err(FntError::BadMagic(magic));
    }
    let font_type = data[4];
    if !matches!(font_type, 1 | 2 | 4) {
        return Err(FntError::UnsupportedBitDepth(font_type));
    }

    let cell_height = data[5];
    let horizontal_spacing = data[6];
    let baseline_offset = data[7];
    let mut glyphs: Box<[Option<FntGlyph>; GLYPH_COUNT]> = Box::new([(); GLYPH_COUNT].map(|_| None));

    for code in 0..GLYPH_COUNT {
        let at = TABLE_OFFSET + code * 4;
        let entry = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
        let width = (entry & 255) as u8;
        if width == 0 {
            continue;
        }
        let offset = (entry >> 8) as usize;
        if offset + 2 > data.len() {
            return Err(FntError::GlyphOffsetOutOfBounds { code, offset });
        }
        let y_offset = data[offset];
        let rows = data[offset + 1];
        let bits = width as usize * rows as usize * font_type as usize;
        let bitmap_bytes = bits.div_ceil(8);
        let needed = 2 + bitmap_bytes;
        let available = data.len() - offset;
        if available < needed {
            return Err(FntError::GlyphDataTruncated { code, needed, available });
        }
        let bitmap = &data[offset + 2..offset + needed];
        let pixels = decode_pixels(bitmap, width as usize, rows as usize, font_type);
        glyphs[code] = Some(FntGlyph {
            width,
            y_offset,
            rows,
            data_offset: offset,
            bitmap_len: bitmap_bytes,
            pixels,
        });
    }

    Ok(FntFont {
        font_type,
        cell_height,
        horizontal_spacing,
        baseline_offset,
        glyphs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pff::Pff;

    fn synthetic_mono_font() -> Vec<u8> {
        let mut data = vec![0u8; TABLE_OFFSET + TABLE_SIZE];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 1;
        data[5] = 7;
        data[6] = 1;
        data[7] = 3;
        // ASCII '1': width 3, data at the end of the 256-entry directory.
        let entry_at = TABLE_OFFSET + b'1' as usize * 4;
        let offset = (TABLE_OFFSET + TABLE_SIZE) as u32;
        let entry = ((offset << 8) | 3).to_le_bytes();
        data[entry_at..entry_at + 4].copy_from_slice(&entry);
        // y_offset=1, rows=3, rows 010/111/010 in one continuous LSB-first stream.
        data.extend_from_slice(&[1, 3, 0b1011_1010, 0]);
        data
    }

    #[test]
    fn parses_synthetic_mono_font_lsb_first() {
        let font = parse(&synthetic_mono_font()).unwrap();
        assert_eq!(font.font_type, 1);
        assert_eq!(font.cell_height, 7);
        assert_eq!(font.horizontal_spacing, 1);
        assert_eq!(font.baseline_offset, 3);
        let glyph = font.glyph(b'1').unwrap();
        assert_eq!((glyph.width, glyph.y_offset, glyph.rows), (3, 1, 3));
        assert_eq!(glyph.data_offset, TABLE_OFFSET + TABLE_SIZE);
        assert_eq!(glyph.bitmap_len, 2);
        let rows: Vec<u8> = (0..3)
            .flat_map(|y| (0..3).map(move |x| glyph.pixel(x, y)))
            .collect();
        assert_eq!(rows, vec![0, 1, 0, 1, 1, 1, 0, 1, 0]);
        assert!(font.glyph(b'2').is_none());
    }

    #[test]
    fn rejects_wrong_magic() {
        let mut data = synthetic_mono_font();
        data[0] = b'X';
        assert!(matches!(parse(&data), Err(FntError::BadMagic(_))));
    }

    /// Validation against the real RESOURCE.PFF. Skipped when game data is not
    /// present, since the archive is copyrighted data and is never committed.
    #[test]
    fn parses_real_hud8_font() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Resource.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        let bytes = pff.extract("HUD8.FNT").unwrap().expect("HUD8.FNT in RESOURCE.PFF");
        let font = parse(&bytes).unwrap();
        assert_eq!(font.font_type, 1);
        assert_eq!(font.cell_height, 7);
        assert_eq!(font.horizontal_spacing, 1);
        assert_eq!(font.baseline_offset, 3);
        let space = font.glyph(b' ').expect("space entry defined");
        assert_eq!(space.width, 3);
        assert_eq!(space.rows, 0);
        assert_eq!(font.advance_width(b' '), 4);
        assert_eq!(font.advance_width(0x1e), 0, "undefined entries have zero advance");
        for digit in b'0'..=b'9' {
            let glyph = font.glyph(digit).expect("digit glyph defined");
            assert!(glyph.width > 0);
            assert!(glyph.rows > 0);
            assert!(glyph.pixels.iter().any(|&p| p != 0));
        }
        assert!(font.defined_glyph_count() > 90);
        let defined: Vec<u8> = (0u16..=255).map(|c| c as u8).filter(|&c| font.glyph(c).is_some()).collect();
        let mut ranges = Vec::new();
        for run in defined.chunk_by(|a, b| u16::from(*b) == u16::from(*a) + 1) {
            let first = run[0];
            let last = run[run.len() - 1];
            ranges.push(if first == last {
                format!("{first:02x}")
            } else {
                format!("{first:02x}-{last:02x}")
            });
        }
        eprintln!(
            "HUD8 defined glyphs: {} codes {}; digit widths {}",
            font.defined_glyph_count(),
            ranges.join(","),
            (b'0'..=b'9')
                .map(|c| font.glyph(c).unwrap().width.to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
    }

    #[test]
    fn parses_all_real_fnt1_bit_depths() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Resource.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        for (name, depth) in [
            ("HUD5.FNT", 1),
            ("HUD8.FNT", 1),
            ("HUD12.FNT", 1),
            ("HUD16.FNT", 1),
            ("HUD24.FNT", 1),
            ("HUD32.FNT", 1),
            ("HELV8.FNT", 2),
            ("HELV12.FNT", 2),
            ("HELV24.FNT", 4),
        ] {
            let bytes = pff.extract(name).unwrap().expect(name);
            let font = parse(&bytes).unwrap();
            assert_eq!(font.bits_per_pixel(), depth, "{name}");
            assert!(font.defined_glyph_count() > 0, "{name}");
            eprintln!(
                "{name}: type={} cell_height={} horizontal_spacing={} baseline={} glyphs={}",
                font.font_type,
                font.cell_height,
                font.horizontal_spacing,
                font.baseline_offset,
                font.defined_glyph_count()
            );
        }
    }

    #[test]
    fn glyph_bitstream_is_continuous_across_rows() {
        // Width 3, bpp 2, two rows. These six 2-bit values occupy twelve bits
        // continuously rather than being padded to a byte or word per row.
        let mut data = vec![0u8; TABLE_OFFSET + TABLE_SIZE];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 2;
        let entry_at = TABLE_OFFSET + b'A' as usize * 4;
        let offset = (TABLE_OFFSET + TABLE_SIZE) as u32;
        data[entry_at..entry_at + 4].copy_from_slice(&((offset << 8) | 3).to_le_bytes());
        data.extend_from_slice(&[0, 2, 0b1110_0100, 0b0000_1101]);
        let font = parse(&data).unwrap();
        let glyph = font.glyph(b'A').unwrap();
        let values: Vec<u8> = (0..2)
            .flat_map(|y| (0..3).map(move |x| glyph.pixel(x, y)))
            .collect();
        assert_eq!(values, vec![0, 1, 2, 3, 1, 3]);
    }
}
