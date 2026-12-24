//! Retail moving-map object glyphs extracted from the game HUD fonts.
//!
//! The oracle's moving-map object pass draws one font glyph per object at
//! character `object_class + 1` (byte-decoded in `comanche/src/mfd.rs`):
//! class 0 is the generic boxed-X marker, 1 tracked vehicles, 2 fixed-wing,
//! 3 helicopters, 4 guns/artillery, 5 missile launchers, 6 the FARP pad.
//! The glyphs are single-bit masks drawn in a pen color, so the server
//! renders them white-on-transparent and the web canvas tints per team.

use crate::terrain_map::encode_png_rgba;

/// Fonts tried in order — largest cell first so the screen-fixed web
/// markers stay crisp. All of them carry the pictograph glyphs at the low
/// character codes; `HUD32.FNT` is deliberately absent (it holds only the
/// ten large circled symbols at codes 16..=25, not the object set).
pub const GLYPH_FONT_CANDIDATES: [&str; 4] = ["HUD24.FNT", "HUD16.FNT", "HUD12.FNT", "HUD8.FNT"];

/// Render one glyph of the given font bytes as a white-on-transparent
/// RGBA PNG tightly cropped to the glyph bitmap. Centering is intrinsic:
/// the oracle centers on half the glyph width, so the bitmap's own center
/// is the marker center.
pub fn render_map_glyph_png(font_bytes: &[u8], code: u8) -> Result<Vec<u8>, String> {
    let font = cg_asset::parse_fnt(font_bytes).map_err(|e| format!("not an FNT1 font: {e}"))?;
    let glyph = font
        .glyph(code)
        .ok_or_else(|| format!("glyph {code} undefined in font"))?;
    let width = glyph.width as usize;
    let rows = glyph.rows as usize;
    if width == 0 || rows == 0 {
        return Err(format!("glyph {code} is blank"));
    }
    let mut rgba = vec![0u8; width * rows * 4];
    for row in 0..rows {
        for column in 0..width {
            if glyph.pixel(column, row) != 0 {
                let base = (row * width + column) * 4;
                rgba[base] = 255;
                rgba[base + 1] = 255;
                rgba[base + 2] = 255;
                rgba[base + 3] = 255;
            }
        }
    }
    Ok(encode_png_rgba(width, rows, &rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal FNT1 with one 3×3 plus-shaped glyph at code 0x31 — same
    /// fixture shape as the `cg-tools` fnt tests.
    fn synthetic_font() -> Vec<u8> {
        let mut data = vec![0u8; 8 + 256 * 4];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 1;
        data[5] = 7;
        data[6] = 1;
        data[7] = 3;
        let entry_at = 8 + 0x31usize * 4;
        let offset = (8 + 256 * 4) as u32;
        data[entry_at..entry_at + 4].copy_from_slice(&((offset << 8) | 3).to_le_bytes());
        data.extend_from_slice(&[1, 3, 0b1011_1010, 0]);
        data
    }

    #[test]
    fn rejects_non_font_bytes() {
        assert!(render_map_glyph_png(b"not a font", 1).is_err());
    }

    #[test]
    fn rejects_undefined_glyph() {
        assert!(render_map_glyph_png(&synthetic_font(), 1).is_err());
    }

    #[test]
    fn renders_white_mask_with_transparent_background() {
        let png = render_map_glyph_png(&synthetic_font(), 0x31).unwrap();
        assert_eq!(&png[0..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        // IHDR color type 6 (RGBA) sits at byte 25 of the stream.
        assert_eq!(png[25], 6);
    }
}
