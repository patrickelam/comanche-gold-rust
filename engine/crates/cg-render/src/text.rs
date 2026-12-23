//! FNT1 text drawing for indexed-color framebuffers.
//!
//! The renderer writes every nonzero source glyph pixel with the current pen
//! palette index. This deliberately flattens the font's intensity/control
//! values for the first implementation; color-ramp resolution is integration
//! policy rather than font parsing. Pipe escape handling is intentionally
//! minimal: `|cNN` is recognized and consumed without changing the pen, and
//! unknown pipe opcodes are consumed as one-byte no-ops. Plain ASCII text,
//! blank advancement, carriage return, and line feed are implemented.

use cg_asset::FntFont;
use std::fmt;

use crate::Frame;

#[derive(Debug)]
pub enum TextError {
    FramebufferTooShort { len: usize, needed: usize },
}

impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TextError::FramebufferTooShort { len, needed } => write!(
                f,
                "indexed framebuffer has {len} bytes but stride/height require {needed}"
            ),
        }
    }
}

impl std::error::Error for TextError {}

/// Final text cursor and horizontal high-water mark after drawing/measuring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextCursor {
    pub x: i32,
    pub y: i32,
    pub max_x: i32,
}

#[derive(Debug, Clone, Copy)]
struct LayoutState {
    origin_x: i32,
    cursor: TextCursor,
}

fn consume_pipe_escape(bytes: &[u8], index: &mut usize) -> bool {
    // The byte at *index is the opcode following '|'. Most opcodes are
    // positional one-byte commands in the oracle. The color command has a
    // two-decimal-digit color selector after the opcode. A doubled pipe is
    // the oracle's end-of-text escape. The return value is true when the
    // whole string should terminate.
    if *index >= bytes.len() {
        return false;
    }
    let opcode = bytes[*index];
    *index += 1;
    if opcode == b'|' {
        return true;
    }
    if opcode == b'c' {
        for _ in 0..2 {
            if *index < bytes.len() {
                *index += 1;
            }
        }
    }
    false
}

fn advance_byte(font: &FntFont, state: &mut LayoutState, byte: u8) {
    match byte {
        b'\r' | b'\n' => {
            state.cursor.x = state.origin_x;
            state.cursor.y += font.line_advance();
        }
        _ => {
            state.cursor.x += font.advance_width(byte);
            state.cursor.max_x = state.cursor.max_x.max(state.cursor.x);
        }
    }
}

fn layout_byte(font: &FntFont, state: &mut LayoutState, bytes: &[u8], index: &mut usize) -> bool {
    let byte = bytes[*index];
    *index += 1;
    if byte == b'|' {
        consume_pipe_escape(bytes, index)
    } else {
        advance_byte(font, state, byte);
        false
    }
}

/// Measure plain-text advancement without framebuffer writes. The returned
/// cursor is the same cursor produced by a draw call starting at (`x`, `y`).
pub fn measure_text(font: &FntFont, x: i32, y: i32, text: &str) -> TextCursor {
    let mut state = LayoutState {
        origin_x: x,
        cursor: TextCursor { x, y, max_x: x },
    };
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        if layout_byte(font, &mut state, bytes, &mut index) {
            break;
        }
    }
    state.cursor
}

fn plot(pixels: &mut [u8], stride: usize, width: usize, height: usize, x: i32, y: i32, pen: u8) {
    if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
        return;
    }
    let at = y as usize * stride + x as usize;
    if at < pixels.len() {
        pixels[at] = pen;
    }
}

/// Draw one glyph with its cell top at (`x`, `y`); the glyph's own row offset
/// selects where bitmap rows start inside that cell. Undefined glyphs paint
/// nothing. The directory width plus the font's horizontal spacing, including
/// zero-bitmap blank glyphs such as space, controls advancement.
pub fn draw_glyph_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    font: &FntFont,
    ch: u8,
    x: i32,
    y: i32,
    pen: u8,
) {
    let Some(glyph) = font.glyph(ch) else {
        return;
    };
    let top = y + i32::from(glyph.y_offset);
    for row in 0..glyph.rows as usize {
        for col in 0..glyph.width as usize {
            if glyph.pixel(col, row) != 0 {
                plot(
                    pixels,
                    stride,
                    width,
                    height,
                    x + col as i32,
                    top + row as i32,
                    pen,
                );
            }
        }
    }
}

/// Draw text into a row-major indexed-color framebuffer. `x` and `y` are the
/// left edge and top row of the first glyph cell. `stride` is measured in
/// pixels and may be larger than `width` to render into a subrectangle.
///
/// Escape support is intentionally minimal. In particular, `|cNN` is consumed
/// but currently leaves `pen` unchanged.
pub fn draw_text_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    font: &FntFont,
    x: i32,
    y: i32,
    text: &str,
    pen: u8,
) -> Result<TextCursor, TextError> {
    let needed = stride.saturating_mul(height.saturating_sub(1)) + width;
    if height != 0 && pixels.len() < needed {
        return Err(TextError::FramebufferTooShort { len: pixels.len(), needed });
    }

    let bytes = text.as_bytes();
    let mut cursor_x = x;
    let mut cursor_y = y;
    let mut max_x = x;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        index += 1;
        match byte {
            b'|' => {
                if consume_pipe_escape(bytes, &mut index) {
                    break;
                }
            }
            b'\r' | b'\n' => {
                cursor_x = x;
                cursor_y += font.line_advance();
            }
            _ => {
                draw_glyph_indexed(
                    pixels,
                    stride,
                    width,
                    height,
                    font,
                    byte,
                    cursor_x,
                    cursor_y,
                    pen,
                );
                cursor_x += font.advance_width(byte);
                max_x = max_x.max(cursor_x);
            }
        }
    }
    Ok(TextCursor { x: cursor_x, y: cursor_y, max_x })
}

/// Convenience wrapper for the renderer's canonical [`Frame`] type. Depth is
/// intentionally untouched: text is a late overlay, not scene geometry.
pub fn draw_text(
    frame: &mut Frame,
    font: &FntFont,
    x: i32,
    y: i32,
    text: &str,
    pen: u8,
) -> Result<TextCursor, TextError> {
    draw_text_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        font,
        x,
        y,
        text,
        pen,
    )
}

/// Draw into an indexed framebuffer using the oracle's baseline-like vertical
/// coordinate rather than a cell-top coordinate. The returned cursor is also
/// in baseline coordinates.
pub fn draw_text_baseline_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    font: &FntFont,
    x: i32,
    baseline_y: i32,
    text: &str,
    pen: u8,
) -> Result<TextCursor, TextError> {
    let mut cursor = draw_text_indexed(
        pixels,
        stride,
        width,
        height,
        font,
        x,
        font.cell_top_for_baseline(baseline_y),
        text,
        pen,
    )?;
    cursor.y += i32::from(font.baseline_offset);
    Ok(cursor)
}

/// Frame convenience wrapper using the oracle's baseline-like vertical
/// coordinate. The returned cursor is also in baseline coordinates.
pub fn draw_text_baseline(
    frame: &mut Frame,
    font: &FntFont,
    x: i32,
    baseline_y: i32,
    text: &str,
    pen: u8,
) -> Result<TextCursor, TextError> {
    draw_text_baseline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        font,
        x,
        baseline_y,
        text,
        pen,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_asset::{parse_fnt, pff::Pff};

    fn test_font() -> FntFont {
        // 3×3 '1' bitmap in a 256-entry mono FNT1 directory.
        let mut data = vec![0u8; 8 + 256 * 4];
        data[0..4].copy_from_slice(b"FNT1");
        data[4] = 1;
        data[5] = 5;
        data[6] = 1;
        data[7] = 2;
        let glyph_offset = data.len() as u32;
        let entry_at = 8 + b'1' as usize * 4;
        data[entry_at..entry_at + 4].copy_from_slice(&((glyph_offset << 8) | 3).to_le_bytes());
        data.extend_from_slice(&[0, 3, 0b1011_1010, 0]);
        parse_fnt(&data).unwrap()
    }

    #[test]
    fn draws_ascii_and_reports_cursor() {
        let font = test_font();
        let mut frame = Frame::new(16, 8);
        let cursor = draw_text(&mut frame, &font, 1, 2, "1", 99).unwrap();
        assert_eq!(cursor.x, 5);
        assert_eq!(cursor.max_x, 5);
        assert!(frame.pixels.iter().any(|&p| p == 99));
        assert_eq!(frame.pixels[2 * 16 + 2], 99);
        assert!(frame.depth.iter().all(|&d| d == u32::MAX));
    }

    #[test]
    fn pipe_color_escape_is_consumed_without_painting() {
        let font = test_font();
        let mut plain = Frame::new(16, 8);
        let mut escaped = Frame::new(16, 8);
        draw_text(&mut plain, &font, 0, 0, "11", 7).unwrap();
        draw_text(&mut escaped, &font, 0, 0, "1|c001", 7).unwrap();
        assert_eq!(plain.pixels, escaped.pixels);
    }

    #[test]
    fn doubled_pipe_terminates_text() {
        let font = test_font();
        let mut frame = Frame::new(16, 8);
        let cursor = draw_text(&mut frame, &font, 0, 0, "1||1", 7).unwrap();
        assert_eq!(cursor.x, 4);
    }

    #[test]
    fn baseline_coordinate_matches_cell_top_coordinate() {
        let font = test_font();
        let mut top = Frame::new(16, 8);
        let mut baseline = Frame::new(16, 8);
        draw_text(&mut top, &font, 1, 2, "1", 9).unwrap();
        let cursor = draw_text_baseline(&mut baseline, &font, 1, 4, "1", 9).unwrap();
        assert_eq!(top.pixels, baseline.pixels);
        assert_eq!(cursor.y, 4);
    }

    #[test]
    fn newlines_use_cell_height_plus_fixed_leading() {
        let font = test_font();
        let measured = measure_text(&font, 3, 4, "1\n1");
        assert_eq!(measured.x, 7);
        assert_eq!(measured.y, 10);
    }

    fn real_hud8_font() -> Option<FntFont> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Resource.pff");
        let Ok(file) = std::fs::File::open(&path) else {
            eprintln!("skipping: {} not present", path.display());
            return None;
        };
        let mut pff = Pff::open(std::io::BufReader::new(file)).unwrap();
        let bytes = pff.extract("HUD8.FNT").unwrap().expect("HUD8.FNT in RESOURCE.PFF");
        Some(parse_fnt(&bytes).unwrap())
    }

    #[test]
    fn real_hud8_renders_digits() {
        let Some(font) = real_hud8_font() else { return };
        let mut frame = Frame::new(80, 24);
        let cursor = draw_text(&mut frame, &font, 2, 2, "123", 42).unwrap();
        assert!(cursor.x > 2);
        assert!(frame.pixels.iter().filter(|&&p| p == 42).count() > 10);
    }

    #[test]
    fn real_hud8_apostrophe_uses_oracle_diagonal_shape() {
        let Some(font) = real_hud8_font() else { return };
        let glyph = font.glyph(b'\'').expect("HUD8 apostrophe glyph");
        assert_eq!((glyph.width, glyph.y_offset, glyph.rows), (2, 1, 2));
        assert_ne!(glyph.pixel(1, 0), 0);
        assert_eq!(glyph.pixel(0, 0), 0);
        assert_ne!(glyph.pixel(0, 1), 0);
        assert_eq!(glyph.pixel(1, 1), 0);

        let mut frame = Frame::new(32, 16);
        draw_text(&mut frame, &font, 2, 2, "'", 42).unwrap();
        let stride = frame.width;
        assert_eq!(frame.pixels[3 * stride + 3], 42);
        assert_eq!(frame.pixels[4 * stride + 2], 42);
        assert_eq!(frame.pixels[3 * stride + 2], 0);
        assert_eq!(frame.pixels[4 * stride + 3], 0);
    }

    #[test]
    fn real_hud8_lets_paints_apostrophe_at_advanced_cursor() {
        let Some(font) = real_hud8_font() else { return };
        let prefix_width = measure_text(&font, 0, 0, "let").x;
        let apostrophe_x = 2 + prefix_width;
        let mut frame = Frame::new(96, 24);
        draw_text(&mut frame, &font, 2, 2, "let's", 42).unwrap();
        let stride = frame.width;
        assert_eq!(frame.pixels[3 * stride + apostrophe_x as usize + 1], 42);
        assert_eq!(frame.pixels[4 * stride + apostrophe_x as usize], 42);
    }
}
