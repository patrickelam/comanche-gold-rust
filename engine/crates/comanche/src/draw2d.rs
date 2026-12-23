use cg_asset::FntFont;
use cg_render::text::{draw_text_baseline, measure_text};
use cg_render::Frame;

use crate::hud;

fn put_pixel(
    out: &mut [u8],
    frame_width: i32,
    frame_height: i32,
    pixel_x: i32,
    pixel_y: i32,
    color: u8,
) {
    if pixel_x >= 0 && pixel_x < frame_width && pixel_y >= 0 && pixel_y < frame_height {
        let pixel_index = pixel_y as usize * frame_width as usize + pixel_x as usize;
        if pixel_index < out.len() {
            out[pixel_index] = color;
        }
    }
}

pub(crate) fn fill_rect(
    out: &mut [u8],
    width: i32,
    height: i32,
    rect_x: i32,
    rect_y: i32,
    rect_width: i32,
    rect_height: i32,
    color: u8,
) {
    for row in rect_y..rect_y + rect_height {
        for col in rect_x..rect_x + rect_width {
            put_pixel(out, width, height, col, row, color);
        }
    }
}

fn glyph_rows(ch: char) -> [u8; 5] {
    match ch {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 6, 4, 6, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [5, 7, 7, 7, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 7, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 7, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 1, 1],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '-' => [0, 0, 7, 0, 0],
        '+' => [0, 2, 7, 2, 0],
        ',' => [0, 0, 0, 2, 4],
        '.' => [0, 0, 0, 0, 2],
        ':' => [0, 2, 0, 2, 0],
        '_' => [0, 0, 0, 0, 7],
        '/' => [1, 1, 2, 4, 4],
        _ => [0, 0, 0, 0, 0],
    }
}

pub(crate) fn draw_text(
    out: &mut [u8],
    frame_width: i32,
    frame_height: i32,
    text: &str,
    x: i32,
    y: i32,
    scale: i32,
    color: u8,
) {
    let mut cursor_x = x;
    for ch in text.chars().map(|c| c.to_ascii_uppercase()) {
        if ch == ' ' {
            cursor_x += 4 * scale;
            continue;
        }
        for (row, bits) in glyph_rows(ch).iter().enumerate() {
            for col in 0..3 {
                if bits & (4 >> col) != 0 {
                    for scale_y in 0..scale {
                        for scale_x in 0..scale {
                            put_pixel(
                                out,
                                frame_width,
                                frame_height,
                                cursor_x + col as i32 * scale + scale_x,
                                y + row as i32 * scale + scale_y,
                                color,
                            );
                        }
                    }
                }
            }
        }
        cursor_x += 4 * scale;
    }
}

pub(crate) fn draw_centered(
    out: &mut [u8],
    frame_width: i32,
    frame_height: i32,
    text: &str,
    y: i32,
    scale: i32,
    color: u8,
) {
    let text_width = text.chars().count() as i32 * 4 * scale;
    draw_text(
        out,
        frame_width,
        frame_height,
        text,
        (frame_width - text_width) / 2,
        y,
        scale,
        color,
    );
}

/// Centered cockpit overlay text in the oracle FONTMGR form. The byte-
/// decoded in-mission overlay path selects font bank `4+resolution_class`
/// (HUD8/HUD12/HUD16/HUD24), centers horizontally, and passes string bytes
/// directly to the FNT1 glyph painter without case conversion. That direct
/// byte path is important for punctuation such as ASCII apostrophe 0x27.
pub(crate) fn draw_fnt_centered(
    frame: &mut Frame,
    font: &FntFont,
    text: &str,
    baseline: i32,
    color: u8,
) {
    let width = measure_text(font, 0, baseline, text).max_x;
    let x = (frame.width as i32 - width) / 2;
    let _ = draw_text_baseline(frame, font, x, baseline, text, color);
}

/// Centered mission-end text using the oracle HUD font when the asset is
/// available, with the bitmap-font fallback retained for synthetic/test frames.
pub(crate) fn draw_hud_centered(
    frame: &mut Frame,
    fonts: &hud::HudFonts,
    text: &str,
    baseline: i32,
    scale: i32,
    color: u8,
) {
    if let Some(font) = fonts.for_width(frame.width) {
        draw_fnt_centered(frame, font, text, baseline, color);
    } else {
        let width = frame.width as i32;
        let height = frame.height as i32;
        draw_centered(
            &mut frame.pixels,
            width,
            height,
            text,
            baseline,
            scale,
            color,
        );
    }
}
