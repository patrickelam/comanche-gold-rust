//! Frontend menu visual layer - frame styles, color state, shade ramps, and
//! screen artwork compositing for the FONTMGR/MNU menu system.
//!
//! Oracle reference: `docs/specs/menu-flow-spec.md` §1. Three frame styles
//! are installed by function-pointer triplets in the oracle:
//!
//! - boxed (`menu_frame_style_boxed` 00411e9d): raised-bevel panel drawn by
//!   `menu_frame_draw_boxed` 00411ec4 - bevel edges in resolved scheme
//!   entries 14/15/16, interior remapped through the 256-byte brightness
//!   translation table DAT_00417eac (read-modify-write), black drop-shadow
//!   column/row punched at the right and bottom;
//! - shadow (`menu_frame_style_shadow` 00411e77): translucent drop-shadow
//!   `menu_shadow_frame_draw` 0041215e - darkens a region extending
//!   (w*5/64, h*5/128) beyond the menu rect by remapping existing
//!   framebuffer pixels through a shading table, no opaque border;
//! - none (`menu_frame_style_none` 00411e51): bare text with font-metric
//!   underline - no frame primitive at all.
//!
//! The 0x36-byte color state copied by `menu_colors_load_default` 0041229a /
//! `menu_colors_load_alt` 004122ad is eighteen RGB triples, byte-exact
//! extracted from the oracle binary and nearest-matched into the negotiated
//! palette (`palette_standard_colors_resolve` 004181fc resolves 0x12 colors
//! into DAT_004181b4..c5; the frame edge bytes DAT_004181c2/c3/c4 are
//! entries 14/15/16 of that resolved array).
//!
//! Everything here is a pure primitive over indexed-color pixel buffers; the
//! MNU interpreter owns layout, text, and input.

use cg_render::palette::{PaletteMatcher, GAMMA_INVERSE, GAMMA_LINEAR};

/// Byte-exact default menu color scheme (`menu_colors_load_default` source
/// DAT_004122c0): eighteen RGB triples. Entries 0/1 white pair, 2/3 red,
/// 4/5 green, 6/7 blue, 8/9 yellow, 10/11 orange (bright then dim within
/// each pair), 12..17 the gray ramp light-to-black.
pub const MENU_SCHEME_DEFAULT_RGB: [[u8; 3]; 18] = [
    [255, 255, 255],
    [161, 161, 161],
    [255, 103, 103],
    [146, 49, 49],
    [51, 255, 51],
    [29, 146, 29],
    [51, 203, 255],
    [29, 117, 146],
    [249, 249, 63],
    [147, 147, 36],
    [255, 151, 79],
    [146, 86, 45],
    [223, 223, 223],
    [193, 193, 193],
    [161, 161, 161],
    [125, 125, 125],
    [84, 84, 84],
    [0, 0, 0],
];

/// Byte-exact alternate menu color scheme (`menu_colors_load_alt` source
/// DAT_004122f6), installed with the shadow frame style. Differs from the
/// default in the blue pair, the orange pair, and one gray-ramp step.
pub const MENU_SCHEME_ALT_RGB: [[u8; 3]; 18] = [
    [255, 255, 255],
    [161, 161, 161],
    [255, 103, 103],
    [146, 49, 49],
    [51, 255, 51],
    [29, 146, 29],
    [112, 199, 255],
    [23, 112, 171],
    [249, 249, 63],
    [147, 147, 36],
    [255, 168, 71],
    [146, 100, 45],
    [223, 223, 223],
    [193, 193, 193],
    [161, 161, 161],
    [115, 115, 115],
    [84, 84, 84],
    [0, 0, 0],
];

/// Oracle shade-ramp tint target RGB at DAT_0041b868: the dark blue-black
/// every standard color ramp blends toward (`color_ramp_build` input).
pub const RAMP_TINT_RGB: [u8; 3] = [0, 33, 53];

/// Scheme entry indices with fixed semantic roles. The bright/dim pairs are
/// indexed as `pair_base(color)` / `pair_base(color) + 1`.
pub mod scheme_entry {
    #![allow(dead_code)]

    pub const WHITE_BRIGHT: usize = 0;
    pub const WHITE_DIM: usize = 1;
    pub const RED_BRIGHT: usize = 2;
    pub const RED_DIM: usize = 3;
    pub const GREEN_BRIGHT: usize = 4;
    pub const GREEN_DIM: usize = 5;
    pub const BLUE_BRIGHT: usize = 6;
    pub const BLUE_DIM: usize = 7;
    pub const YELLOW_BRIGHT: usize = 8;
    pub const YELLOW_DIM: usize = 9;
    pub const ORANGE_BRIGHT: usize = 10;
    pub const ORANGE_DIM: usize = 11;
    /// Frame edge bytes: the oracle frame draws read DAT_004181c2/c3/c4,
    /// which are resolved entries 14/15/16 of the scheme array.
    pub const FRAME_EDGE_LIGHT: usize = 14;
    pub const FRAME_EDGE_CORNER: usize = 15;
    pub const FRAME_EDGE_DARK: usize = 16;
    pub const BLACK: usize = 17;
}

#[derive(Clone, Copy)]
struct MenuMatchEntry {
    r: u8,
    g: u8,
    b: u8,
    index: u8,
}

/// Oracle nearest matcher over the committed menu palette - the
/// `palette_nearest_color` 00417740 scan over the `palette_sort_build`
/// 00417620 candidate table at DAT_004171a0: halved RGB triples covering
/// all 256 palette entries, selection-sorted by green with swap targets
/// at positions 1..=254 and candidates running through position 255 (the
/// tail entry can migrate forward). Before sorting, the oracle's fixup at
/// 00417674 duplicates candidate entry 254's RGB into entry 255 and its
/// index-map slot into position 255 - so the forced-white palette slot
/// never enters the table and winning a 255-position lookup reports 254.
/// Position zero is never scanned: palette index zero stays the reserved
/// transparency key and forced white never wins a lookup.
pub struct MenuPaletteMatcher {
    entries: [MenuMatchEntry; 256],
    green_first: [u8; 128],
}

/// Last candidate-table position the expansion scan reaches.
const MATCH_LAST: usize = 255;

impl MenuPaletteMatcher {
    pub fn new(palette: &[[u8; 3]; 256]) -> Self {
        let mut entries = [MenuMatchEntry {
            r: 0,
            g: 0,
            b: 0,
            index: 0,
        }; 256];
        for (index, rgb) in palette.iter().enumerate() {
            entries[index] = MenuMatchEntry {
                r: rgb[0] >> 1,
                g: rgb[1] >> 1,
                b: rgb[2] >> 1,
                index: index as u8,
            };
        }
        // DAT_0041749a fixup: entry 255 mirrors entry 254 (RGB and the
        // reported index) - the forced-white palette slot never matches.
        entries[255] = entries[254];
        // Oracle selection sort: swap targets 1..=254, candidates through
        // position 255 - the tail entry migrates forward but no pass ever
        // targets position 255 itself.
        for position in 1..MATCH_LAST {
            let mut best = position;
            for candidate in position..=MATCH_LAST {
                if entries[candidate].g < entries[best].g {
                    best = candidate;
                }
            }
            entries.swap(position, best);
        }
        let mut green_first = [MATCH_LAST as u8; 128];
        let mut position = 1usize;
        for green in 0..128u8 {
            while position != MATCH_LAST && entries[position].g < green {
                position += 1;
            }
            green_first[green as usize] = position as u8;
        }
        MenuPaletteMatcher {
            entries,
            green_first,
        }
    }

    pub fn nearest(&self, rgb: [u8; 3]) -> u8 {
        let target_r = rgb[0] >> 1;
        let target_g = rgb[1] >> 1;
        let target_b = rgb[2] >> 1;

        #[inline]
        fn channel_error(candidate: u8, target: u8, weight: i32) -> u32 {
            let delta = candidate.wrapping_sub(target) as i8 as i32;
            let weighted = delta * weight;
            (weighted * weighted) as u32
        }

        let last = MATCH_LAST as u8;
        let first = self.green_first[target_g as usize];
        let mut down = first;
        let mut up = if first == last { 0 } else { first + 1 };
        let mut best_position = 0u8;
        let mut best_error = u32::MAX;

        while down != 0 || up != 0 {
            if down != 0 {
                let entry = self.entries[down as usize];
                let green_error = channel_error(entry.g, target_g, 45);
                if best_error < green_error {
                    down = 0;
                } else {
                    let partial = green_error + channel_error(entry.r, target_r, 30);
                    if partial < best_error {
                        let total = partial + channel_error(entry.b, target_b, 25);
                        if total < best_error {
                            best_position = down;
                            best_error = total;
                            if total == 0 {
                                break;
                            }
                        }
                    }
                    down = down.wrapping_sub(1);
                }
            }
            if up != 0 {
                let entry = self.entries[up as usize];
                let green_error = channel_error(entry.g, target_g, 45);
                if best_error < green_error {
                    up = 0;
                } else {
                    let partial = green_error + channel_error(entry.r, target_r, 30);
                    if partial < best_error {
                        let total = partial + channel_error(entry.b, target_b, 25);
                        if total < best_error {
                            best_position = up;
                            best_error = total;
                            if total == 0 {
                                break;
                            }
                        }
                    }
                    up = if up == last { 0 } else { up + 1 };
                }
            }
        }

        self.entries[best_position as usize].index
    }
}

/// The eighteen scheme colors resolved into palette indices - the host
/// equivalent of the DAT_004181b4..c5 resolved-color array built by
/// `palette_standard_colors_resolve` 004181fc.
#[derive(Clone, Copy, Debug)]
pub struct MenuColors {
    pub indices: [u8; 18],
}

impl MenuColors {
    /// Nearest-match the eighteen scheme RGBs into the negotiated palette,
    /// the oracle `palette_standard_colors_resolve` semantics.
    #[cfg(test)]
    pub fn resolve(scheme: &[[u8; 3]; 18], matcher: &PaletteMatcher) -> Self {
        Self::resolve_nearest(scheme, &|rgb| matcher.nearest(rgb))
    }

    /// Closure-supplied variant for the committed-palette menu matcher.
    pub fn resolve_nearest(scheme: &[[u8; 3]; 18], nearest: &dyn Fn([u8; 3]) -> u8) -> Self {
        let mut indices = [0u8; 18];
        for (slot, rgb) in indices.iter_mut().zip(scheme.iter()) {
            *slot = nearest(*rgb);
        }
        MenuColors { indices }
    }

    #[cfg(test)]
    pub fn resolve_default(matcher: &PaletteMatcher) -> Self {
        Self::resolve(&MENU_SCHEME_DEFAULT_RGB, matcher)
    }

    pub fn resolve_alt_menu(matcher: &MenuPaletteMatcher) -> Self {
        Self::resolve_nearest(&MENU_SCHEME_ALT_RGB, &|rgb| matcher.nearest(rgb))
    }

    /// Frame edge triple consumed by the boxed/highlight primitives -
    /// oracle bytes DAT_004181c2 (light) / c3 (corner) / c4 (dark).
    pub fn frame_edges(&self) -> FrameEdges {
        FrameEdges {
            light: self.indices[scheme_entry::FRAME_EDGE_LIGHT],
            corner: self.indices[scheme_entry::FRAME_EDGE_CORNER],
            dark: self.indices[scheme_entry::FRAME_EDGE_DARK],
        }
    }
}

/// Frame edge colors in palette indices - the oracle DAT_004181c2/c3/c4
/// byte triple the frame rasterizers read.
#[derive(Clone, Copy, Debug)]
pub struct FrameEdges {
    pub light: u8,
    pub corner: u8,
    pub dark: u8,
}

/// Integer rectangle in framebuffer pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }
}

#[inline]
fn clip_index(width: usize, height: usize, x: i32, y: i32) -> Option<usize> {
    if x >= 0 && y >= 0 && (x as usize) < width && (y as usize) < height {
        Some(y as usize * width + x as usize)
    } else {
        None
    }
}

/// Oracle `color_ramp_build` 0041b8f7: a 24-entry single-hue shade ramp.
///
/// Entry 0 is zero. Entries 1..=15 blend the base channel triplet toward
/// the tint at level steps of 0x10 (levels 0x00..0xe0) in gamma-corrected
/// linear light - per channel
/// `GAMMA_INVERSE[(GAMMA_LINEAR[base] * !level >> 8) +% (GAMMA_LINEAR[tint] * level >> 8)]`
/// with wrapping byte addition, exactly the oracle table arithmetic - and
/// nearest-match the mixed RGB into the palette. Entries 16..=23 duplicate
/// the final (most-tinted) entry, the oracle's eight-entry padding.
pub fn build_color_ramp(
    base_rgb: [u8; 3],
    tint_rgb: [u8; 3],
    matcher: &PaletteMatcher,
) -> [u8; 24] {
    build_color_ramp_nearest(base_rgb, tint_rgb, &|rgb| matcher.nearest(rgb))
}

/// Closure-supplied variant for the committed-palette menu matcher.
pub fn build_color_ramp_nearest(
    base_rgb: [u8; 3],
    tint_rgb: [u8; 3],
    nearest: &dyn Fn([u8; 3]) -> u8,
) -> [u8; 24] {
    let mut ramp = [0u8; 24];
    let mut level: u8 = 0;
    for entry in 1..=15usize {
        let mut mixed = [0u8; 3];
        for channel in 0..3 {
            let base_linear =
                (GAMMA_LINEAR[base_rgb[channel] as usize] as u16 * (!level) as u16) >> 8;
            let tint_linear = (GAMMA_LINEAR[tint_rgb[channel] as usize] as u16 * level as u16) >> 8;
            let summed = (base_linear as u8).wrapping_add(tint_linear as u8);
            mixed[channel] = GAMMA_INVERSE[summed as usize];
        }
        ramp[entry] = nearest(mixed);
        level = level.wrapping_add(16);
    }
    for entry in 16..24usize {
        ramp[entry] = ramp[15];
    }
    ramp
}

/// Oracle DAT_00417eac-style brightness translation table: for every
/// palette index, the nearest index of the color gamma-correctly blended
/// toward `tint` at `level` (0 = identity-ish, 0xff = fully tinted). This
/// is the read-modify-write darkening table both the boxed frame interior
/// and the shadow-style highlight consume. Index 0 maps to 0 - palette
/// index zero is the transparency/black key throughout the oracle 2D paths.
pub fn build_translation_table(
    palette: &[[u8; 3]; 256],
    matcher: &PaletteMatcher,
    tint: [u8; 3],
    level: u8,
) -> Box<[u8; 256]> {
    build_translation_table_nearest(palette, &|rgb| matcher.nearest(rgb), tint, level)
}

/// Closure-supplied variant for the committed-palette menu matcher.
pub fn build_translation_table_nearest(
    palette: &[[u8; 3]; 256],
    nearest: &dyn Fn([u8; 3]) -> u8,
    tint: [u8; 3],
    level: u8,
) -> Box<[u8; 256]> {
    let mut table = Box::new([0u8; 256]);
    for index in 1..256usize {
        let source = palette[index];
        let mut mixed = [0u8; 3];
        for channel in 0..3 {
            let source_linear =
                (GAMMA_LINEAR[source[channel] as usize] as u16 * (!level) as u16) >> 8;
            let tint_linear = (GAMMA_LINEAR[tint[channel] as usize] as u16 * level as u16) >> 8;
            let summed = (source_linear as u8).wrapping_add(tint_linear as u8);
            mixed[channel] = GAMMA_INVERSE[summed as usize];
        }
        table[index] = nearest(mixed);
    }
    table
}

/// Convenience dimming table: the translation table toward black, the
/// common menu darkening. `level` 0x80 is a perceptual half-brightness.
pub fn build_dim_table(
    palette: &[[u8; 3]; 256],
    matcher: &PaletteMatcher,
    level: u8,
) -> Box<[u8; 256]> {
    build_translation_table(palette, matcher, [0, 0, 0], level)
}

/// Dimming-table variant resolved through the committed-palette matcher.
pub fn build_dim_table_nearest(
    palette: &[[u8; 3]; 256],
    nearest: &dyn Fn([u8; 3]) -> u8,
    level: u8,
) -> Box<[u8; 256]> {
    build_translation_table_nearest(palette, nearest, [0, 0, 0], level)
}

/// Boxed frame style - `menu_frame_draw_boxed` 00411ec4 clean-room
/// equivalent. Draws the raised bevel into `pixels` (stride `width`):
///
/// - top edge in `edges.light` with the top-right corner pixel in
///   `edges.corner`;
/// - interior rows: left edge pixel `edges.light`, interior pixels remapped
///   in place through `darken` (framebuffer read-modify-write - the panel
///   artwork/terrain shows through darkened, nothing opaque is filled),
///   right edge pixel `edges.dark`, plus a black shadow pixel just beyond
///   the right edge;
/// - bottom edge: `edges.corner` at the left corner, `edges.dark` across,
///   black shadow pixel beyond the right;
/// - a full black shadow row beneath the frame (palette index 0, the
///   oracle's zeroed drop line).
pub fn draw_boxed_frame(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    rect: Rect,
    edges: FrameEdges,
    darken: &[u8; 256],
) {
    if rect.w < 2 || rect.h < 2 {
        return;
    }
    macro_rules! plot {
        ($x:expr, $y:expr, $color:expr) => {
            if let Some(index) = clip_index(width, height, $x, $y) {
                pixels[index] = $color;
            }
        };
    }
    // Top edge: light across, corner color at the right end.
    for x in rect.x..rect.x + rect.w - 1 {
        plot!(x, rect.y, edges.light);
    }
    plot!(rect.x + rect.w - 1, rect.y, edges.corner);
    // Interior rows: bevel edges, translucent darkened interior, right shadow.
    for y in rect.y + 1..rect.y + rect.h - 1 {
        plot!(rect.x, y, edges.light);
        for x in rect.x + 1..rect.x + rect.w - 1 {
            if let Some(index) = clip_index(width, height, x, y) {
                pixels[index] = darken[pixels[index] as usize];
            }
        }
        plot!(rect.x + rect.w - 1, y, edges.dark);
        plot!(rect.x + rect.w, y, 0);
    }
    // Bottom edge: corner then dark across, trailing shadow pixel.
    let bottom = rect.y + rect.h - 1;
    plot!(rect.x, bottom, edges.corner);
    for x in rect.x + 1..rect.x + rect.w - 1 {
        plot!(x, bottom, edges.dark);
    }
    plot!(rect.x + rect.w - 1, bottom, edges.dark);
    plot!(rect.x + rect.w, bottom, 0);
    // Zeroed drop line beneath the frame, spanning the shadow column too.
    for x in rect.x..=rect.x + rect.w {
        plot!(x, rect.y + rect.h, 0);
    }
}

/// Shadow frame style - `menu_shadow_frame_draw` 0041215e clean-room
/// equivalent. No opaque border: existing framebuffer pixels are darkened
/// in place through `darken`, producing the translucent smoked-glass look
/// over the terrain.
///
/// Byte-verified geometry from the oracle disassembly: the affected region
/// is the menu rect expanded on ALL four sides - `(w*5)/64` columns
/// horizontally and `(h*5)/128` rows vertically per side (the oracle forms
/// totals `w + 2*(w*5/64)` and `h + 2*(h*5/128)` and subtracts one
/// extension from the x/y origin, clamping at the screen top edge). The
/// oracle inner loop remaps through the table pair-wise with fixed-point
/// stepping; the exact source indexing of that resample remains an open
/// decode item, but the net visual effect documented in the fn-db is the
/// darkened glass this primitive produces.
#[cfg(test)]
pub fn draw_shadow_frame(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    rect: Rect,
    darken: &[u8; 256],
) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    let extend_x = rect.w * 5 / 64;
    let extend_y = rect.h * 5 / 128;
    let x0 = rect.x - extend_x;
    let y0 = (rect.y - extend_y).max(0);
    let x1 = rect.x + rect.w + extend_x;
    let y1 = rect.y + rect.h + extend_y;
    for y in y0..y1 {
        for x in x0..x1 {
            if let Some(index) = clip_index(width, height, x, y) {
                pixels[index] = darken[pixels[index] as usize];
            }
        }
    }
}

/// Boxed-style item highlight - `menu_item_highlight_fill` 00411fb7
/// clean-room equivalent: a solid fill of the item rectangle in the frame
/// light color. While the oracle flash counter (DAT_00413d5c) is nonzero
/// the scheme inverts; pass `flash` for that state, which swaps the fill
/// to the dark edge color.
pub fn draw_item_highlight_fill(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    rect: Rect,
    edges: FrameEdges,
    flash: bool,
) {
    let color = if flash { edges.dark } else { edges.light };
    for y in rect.y..rect.y + rect.h {
        for x in rect.x..rect.x + rect.w {
            if let Some(index) = clip_index(width, height, x, y) {
                pixels[index] = color;
            }
        }
    }
}

/// Shadow-style item highlight - `menu_item_highlight_remap` 0041232c
/// clean-room equivalent: a one-pixel border in the frame edge colors with
/// the interior remapped through the translation table (darkened glass
/// rather than an opaque fill). The flash state draws the border in black.
pub fn draw_item_highlight_remap(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    rect: Rect,
    edges: FrameEdges,
    darken: &[u8; 256],
    flash: bool,
) {
    if rect.w < 2 || rect.h < 2 {
        return;
    }
    let border = if flash { 0 } else { edges.corner };
    for x in rect.x..rect.x + rect.w {
        if let Some(index) = clip_index(width, height, x, rect.y) {
            pixels[index] = border;
        }
        if let Some(index) = clip_index(width, height, x, rect.y + rect.h - 1) {
            pixels[index] = if flash { 0 } else { edges.dark };
        }
    }
    for y in rect.y + 1..rect.y + rect.h - 1 {
        if let Some(index) = clip_index(width, height, rect.x, y) {
            pixels[index] = border;
        }
        if let Some(index) = clip_index(width, height, rect.x + rect.w - 1, y) {
            pixels[index] = if flash { 0 } else { edges.dark };
        }
        for x in rect.x + 1..rect.x + rect.w - 1 {
            if let Some(index) = clip_index(width, height, x, y) {
                pixels[index] = darken[pixels[index] as usize];
            }
        }
    }
}

/// Boxed-style title separator strip 004120e2. The oracle draws a three-row
/// bevel across the full frame width at the current text line: dark top,
/// black middle, light bottom, with corner pixels closing the ends.
pub fn draw_boxed_separator(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    frame: Rect,
    y: i32,
    edges: FrameEdges,
) {
    if frame.w < 2 {
        return;
    }
    let x0 = frame.x;
    let x1 = frame.x + frame.w - 1;
    if let Some(index) = clip_index(width, height, x0, y) {
        pixels[index] = edges.corner;
    }
    for x in x0 + 1..x1 {
        if let Some(index) = clip_index(width, height, x, y) {
            pixels[index] = edges.dark;
        }
    }
    for x in x0..=x1 {
        if let Some(index) = clip_index(width, height, x, y + 1) {
            pixels[index] = 0;
        }
        if let Some(index) = clip_index(width, height, x, y + 2) {
            pixels[index] = edges.light;
        }
    }
    if let Some(index) = clip_index(width, height, x1, y + 2) {
        pixels[index] = edges.corner;
    }
}

/// Fixed-color title/separator underline - the shared primitive of
/// `menu_item_underline_draw_fixed` 00412401 (shadow style) and the boxed
/// title strip 004120e2: a clipped horizontal run in one frame color.
pub fn draw_underline(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    len: i32,
    color: u8,
) {
    for xx in x..x + len {
        if let Some(index) = clip_index(width, height, xx, y) {
            pixels[index] = color;
        }
    }
}

// ---------------------------------------------------------------------------
// Screen artwork
// ---------------------------------------------------------------------------

/// Oracle panel filename base at DAT_00411e44. Byte index 6 - the character
/// after the underscore - is the mutable badge character: `O` normally,
/// patched to an aviator-badge digit on screen transitions that reflect the
/// pilot's earned badge (scheme-variable U in spec §2.3).
pub const PANEL_NAME_BASE: &str = "PANEL_OB.PCX";
pub const PANEL_BADGE_BYTE: usize = 6;

/// Patch the badge character of the oracle panel filename. `badge` is the
/// replacement byte at index 6 - `'O'` for the default artwork or a digit
/// for an aviator-badge variant.
pub fn badge_panel_filename(badge: char) -> String {
    let mut bytes = PANEL_NAME_BASE.as_bytes().to_vec();
    bytes[PANEL_BADGE_BYTE] = badge as u8;
    String::from_utf8(bytes).expect("ascii panel name")
}

/// The default panel filename with the `O` badge character unpatched.
pub fn default_panel_filename() -> String {
    badge_panel_filename('O')
}

/// Indexed-color screen artwork ready to blit into a menu frame.
pub struct ScreenArtwork {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// Composite and scale the frontend screen artwork pair - the host
/// equivalent of the oracle transition loader 004c0b43.
///
/// Both images are decoded 8-bit PCX art with file-local palettes. Each is
/// nearest-remapped into the negotiated master palette; the background
/// (COM_BK01.PCX / CMOFLUFF.PCX / CMOFLUF2.PCX family) covers the frame
/// first, then the panel (PANEL_OB.PCX or a badge variant) is overlaid -
/// palette index zero is the transparency key and lets the background show
/// through. When the composited size already matches the target resolution
/// the oracle direct-copies; otherwise it runs the filtered scaler
/// (004528e0, the same palette-correct scaler the cockpit art uses), which
/// needs the 256×256 palette-pair blend table.
#[cfg(test)]
pub fn compose_screen_artwork(
    panel: &cg_asset::pcx::PcxImage,
    background: Option<&cg_asset::pcx::PcxImage>,
    master_palette: &[[u8; 3]; 256],
    blend_table: &[u8],
    target_width: usize,
    target_height: usize,
) -> ScreenArtwork {
    assert_eq!(blend_table.len(), 256 * 256);
    let width = panel.width.max(background.map_or(0, |b| b.width));
    let height = panel.height.max(background.map_or(0, |b| b.height));
    let mut canvas = vec![0u8; width * height];

    // Palette index zero is the transparency/color key in the oracle 2D
    // paths. Nearest-color remapping would otherwise collapse it into a
    // visible master color, so every remap table here pins 0 -> 0 exactly as
    // the mission-side texture registration does.
    if let Some(background) = background {
        if let Some(local) = background.palette.as_ref() {
            let mut table = cg_render::palette_remap_table(local, master_palette);
            table[0] = 0;
            let remapped = cg_render::remap_pixels(&background.pixels, &table);
            blit_opaque(
                &mut canvas,
                width,
                height,
                &remapped,
                background.width,
                background.height,
                false,
            );
        } else {
            blit_opaque(
                &mut canvas,
                width,
                height,
                &background.pixels,
                background.width,
                background.height,
                false,
            );
        }
    }

    let panel_remapped = if let Some(local) = panel.palette.as_ref() {
        let mut table = cg_render::palette_remap_table(local, master_palette);
        table[0] = 0;
        cg_render::remap_pixels(&panel.pixels, &table)
    } else {
        panel.pixels.clone()
    };
    // Index zero is the transparency key: the panel overlays the background
    // only where it is actually painted.
    blit_opaque(
        &mut canvas,
        width,
        height,
        &panel_remapped,
        panel.width,
        panel.height,
        true,
    );

    if width == target_width && height == target_height {
        return ScreenArtwork {
            width,
            height,
            pixels: canvas,
        };
    }
    let scaled = crate::cockpit_light::scale_normal_filtered(
        &canvas,
        width,
        height,
        target_width,
        target_height,
        blend_table,
    );
    ScreenArtwork {
        width: target_width,
        height: target_height,
        pixels: scaled,
    }
}

/// Remap a decoded indexed image into the master palette, preserving the
/// index-zero transparency key exactly like the oracle 2D paths.
#[allow(dead_code)]
fn remap_indexed(image: &cg_asset::pcx::PcxImage, master_palette: &[[u8; 3]; 256]) -> Vec<u8> {
    if let Some(local) = image.palette.as_ref() {
        let mut table = cg_render::palette_remap_table(local, master_palette);
        table[0] = 0;
        cg_render::remap_pixels(&image.pixels, &table)
    } else {
        image.pixels.clone()
    }
}

/// Native-resolution composite for the hi-res menu path: the background
/// covers the whole target frame (filtered-scaled when its source size
/// differs) and the panel artwork is filtered-scaled into `panel_dst` -
/// `(x, y, width, height)` in target pixels - then blitted with palette
/// index zero as the transparency key. This mirrors the oracle transition
/// loader placing the PANEL_* sprite over the screen backdrop inside the
/// smoked-glass frame region at native 640×480 instead of compositing at
/// source size and upscaling afterwards.
#[allow(dead_code)]
pub fn compose_screen_artwork_placed(
    panel: &cg_asset::pcx::PcxImage,
    background: Option<&cg_asset::pcx::PcxImage>,
    master_palette: &[[u8; 3]; 256],
    blend_table: &[u8],
    target_width: usize,
    target_height: usize,
    panel_dst: (i32, i32, i32, i32),
) -> ScreenArtwork {
    assert_eq!(blend_table.len(), 256 * 256);
    let mut canvas = vec![0u8; target_width * target_height];
    if let Some(background) = background {
        let remapped = remap_indexed(background, master_palette);
        if background.width == target_width && background.height == target_height {
            blit_opaque(
                &mut canvas,
                target_width,
                target_height,
                &remapped,
                background.width,
                background.height,
                false,
            );
        } else {
            let scaled = crate::cockpit_light::scale_normal_filtered(
                &remapped,
                background.width,
                background.height,
                target_width,
                target_height,
                blend_table,
            );
            canvas.copy_from_slice(&scaled);
        }
    }
    let (panel_x, panel_y, panel_w, panel_h) = panel_dst;
    if panel_w > 0 && panel_h > 0 {
        let remapped = remap_indexed(panel, master_palette);
        let scaled = crate::cockpit_light::scale_normal_filtered(
            &remapped,
            panel.width,
            panel.height,
            panel_w as usize,
            panel_h as usize,
            blend_table,
        );
        for y in 0..panel_h {
            for x in 0..panel_w {
                let pixel = scaled[y as usize * panel_w as usize + x as usize];
                if pixel == 0 {
                    continue;
                }
                if let Some(index) =
                    clip_index(target_width, target_height, panel_x + x, panel_y + y)
                {
                    canvas[index] = pixel;
                }
            }
        }
    }
    ScreenArtwork {
        width: target_width,
        height: target_height,
        pixels: canvas,
    }
}

fn blit_opaque(
    canvas: &mut [u8],
    canvas_width: usize,
    canvas_height: usize,
    source: &[u8],
    source_width: usize,
    source_height: usize,
    transparent_zero: bool,
) {
    let copy_width = source_width.min(canvas_width);
    let copy_height = source_height.min(canvas_height);
    for y in 0..copy_height {
        for x in 0..copy_width {
            let pixel = source[y * source_width + x];
            if transparent_zero && pixel == 0 {
                continue;
            }
            canvas[y * canvas_width + x] = pixel;
        }
    }
}

/// Blit finished screen artwork into a frame buffer at the origin, the
/// direct-copy half of the oracle transition path.
#[allow(dead_code)]
pub fn blit_screen_artwork(frame: &mut cg_render::Frame, artwork: &ScreenArtwork) {
    blit_opaque(
        &mut frame.pixels,
        frame.width,
        frame.height,
        &artwork.pixels,
        artwork.width,
        artwork.height,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grayscale_palette() -> [[u8; 3]; 256] {
        let mut palette = [[0u8; 3]; 256];
        for (index, entry) in palette.iter_mut().enumerate().skip(1) {
            *entry = [index as u8, index as u8, index as u8];
        }
        palette
    }

    #[test]
    fn scheme_tables_match_oracle_byte_extraction() {
        // Byte-exact DAT_004122c0 / DAT_004122f6 content checkpoints.
        assert_eq!(MENU_SCHEME_DEFAULT_RGB[0], [0xff, 0xff, 0xff]);
        assert_eq!(MENU_SCHEME_DEFAULT_RGB[2], [0xff, 0x67, 0x67]);
        assert_eq!(MENU_SCHEME_DEFAULT_RGB[6], [0x33, 0xcb, 0xff]);
        assert_eq!(MENU_SCHEME_DEFAULT_RGB[10], [0xff, 0x97, 0x4f]);
        assert_eq!(MENU_SCHEME_DEFAULT_RGB[17], [0x00, 0x00, 0x00]);
        assert_eq!(MENU_SCHEME_ALT_RGB[6], [0x70, 0xc7, 0xff]);
        assert_eq!(MENU_SCHEME_ALT_RGB[7], [0x17, 0x70, 0xab]);
        assert_eq!(MENU_SCHEME_ALT_RGB[10], [0xff, 0xa8, 0x47]);
        assert_eq!(MENU_SCHEME_ALT_RGB[15], [0x73, 0x73, 0x73]);
        // Entries 0..5 are shared between the schemes.
        assert_eq!(MENU_SCHEME_ALT_RGB[..6], MENU_SCHEME_DEFAULT_RGB[..6]);
        assert_eq!(RAMP_TINT_RGB, [0x00, 0x21, 0x35]);
    }

    #[test]
    fn resolved_frame_edges_are_scheme_entries_14_to_16() {
        let palette = grayscale_palette();
        let matcher = PaletteMatcher::new(&palette);
        let colors = MenuColors::resolve_default(&matcher);
        let edges = colors.frame_edges();
        assert_eq!(edges.light, colors.indices[14]);
        assert_eq!(edges.corner, colors.indices[15]);
        assert_eq!(edges.dark, colors.indices[16]);
        // Grayscale palette matches light gray a1 entry 14 near-exactly.
        assert!(edges.light.abs_diff(0xa1) <= 1);
        assert!(edges.corner.abs_diff(0x7d) <= 1);
        assert!(edges.dark.abs_diff(0x54) <= 1);
    }

    #[test]
    fn color_ramp_structure_and_monotonic_dimming() {
        let palette = grayscale_palette();
        let matcher = PaletteMatcher::new(&palette);
        let ramp = build_color_ramp([0xff, 0xff, 0xff], RAMP_TINT_RGB, &matcher);
        assert_eq!(ramp[0], 0, "entry zero is the oracle zero byte");
        // Level 0 of entry 1 is the (near-)unblended base color: the oracle
        // gamma roundtrip through the (x * 0xff) >> 8 weight loses one
        // quantization step, so white resolves to the top or one below.
        assert!(ramp[1] >= 0xfe, "ramp[1] = {:#x}", ramp[1]);
        // The padding entries duplicate the final mixed entry.
        for entry in 16..24 {
            assert_eq!(ramp[entry], ramp[15]);
        }
        // In a grayscale palette the nearest-index series is non-increasing
        // as the tint (dark) takes over.
        for entry in 2..15 {
            assert!(
                ramp[entry + 1] <= ramp[entry],
                "ramp dims monotonically at {entry}"
            );
        }
    }

    #[test]
    fn translation_table_dims_and_preserves_zero_key() {
        let palette = grayscale_palette();
        let matcher = PaletteMatcher::new(&palette);
        let table = build_dim_table(&palette, &matcher, 0x80);
        assert_eq!(table[0], 0);
        for index in 2..256usize {
            assert!(table[index] <= index as u8, "dimming never brightens");
        }
        assert!(table[0xff] < 0xff, "bright entries visibly dim");
        // Level zero is a pure gamma roundtrip: the (x * 0xff) >> 8 weight
        // loses at most a couple of quantization steps, never brightens.
        let identity = build_dim_table(&palette, &matcher, 0x00);
        assert!(
            identity[200].abs_diff(200) <= 2,
            "identity drift {}",
            identity[200]
        );
    }

    fn test_edges() -> FrameEdges {
        FrameEdges {
            light: 200,
            corner: 150,
            dark: 100,
        }
    }

    #[test]
    fn boxed_frame_bevel_interior_and_shadow() {
        let (w, h) = (40usize, 30usize);
        let mut pixels = vec![60u8; w * h];
        let darken = {
            let mut t = [0u8; 256];
            for (i, e) in t.iter_mut().enumerate() {
                *e = (i as u8).wrapping_sub(20);
            }
            t
        };
        let rect = Rect::new(4, 3, 20, 12);
        draw_boxed_frame(&mut pixels, w, h, rect, test_edges(), &darken);
        // Top edge light, right corner accented.
        assert_eq!(pixels[3 * w + 4], 200);
        assert_eq!(pixels[3 * w + 22], 200);
        assert_eq!(pixels[3 * w + 23], 150);
        // Interior darkened read-modify-write, not filled: 60 -> 40.
        assert_eq!(pixels[5 * w + 10], 40);
        // Left/right edges of interior rows.
        assert_eq!(pixels[5 * w + 4], 200);
        assert_eq!(pixels[5 * w + 23], 100);
        // Right shadow column inside the frame rows.
        assert_eq!(pixels[5 * w + 24], 0);
        // Bottom edge: corner at left, dark across.
        let bottom = 3 + 12 - 1;
        assert_eq!(pixels[bottom * w + 4], 150);
        assert_eq!(pixels[bottom * w + 10], 100);
        // Shadow row beneath the frame is zeroed across width + shadow column.
        for x in 4..=24 {
            assert_eq!(pixels[(bottom + 1) * w + x], 0, "shadow row at x{x}");
        }
        // Untouched exterior keeps the original pixel.
        assert_eq!(pixels[0], 60);
        assert_eq!(pixels[2 * w + 10], 60);
    }

    #[test]
    fn shadow_frame_extension_geometry() {
        let (w, h) = (200usize, 200usize);
        let mut pixels = vec![100u8; w * h];
        let darken = {
            let mut t = [0u8; 256];
            for (i, e) in t.iter_mut().enumerate() {
                *e = (i as u8) / 2;
            }
            t
        };
        // 64x128 rect: extend_x = 64*5/64 = 5, extend_y = 128*5/128 = 5,
        // expanded on all four sides per the oracle disassembly.
        let rect = Rect::new(10, 10, 64, 128);
        draw_shadow_frame(&mut pixels, w, h, rect, &darken);
        // Interior darkened.
        assert_eq!(pixels[20 * w + 20], 50);
        // Right extension columns darkened, beyond them untouched.
        assert_eq!(
            pixels[20 * w + 78],
            50,
            "extension covers x up to 10+64+5-1=78"
        );
        assert_eq!(pixels[20 * w + 79], 100, "beyond extension untouched");
        // Left extension columns darkened symmetrically.
        assert_eq!(pixels[20 * w + 5], 50, "left extension reaches x=10-5=5");
        assert_eq!(pixels[20 * w + 4], 100, "beyond left extension untouched");
        // Bottom extension rows darkened.
        assert_eq!(
            pixels[142 * w + 20],
            50,
            "extension rows cover y up to 10+128+5-1=142"
        );
        assert_eq!(pixels[143 * w + 20], 100, "beyond extension untouched");
        // Top extension rows darkened symmetrically.
        assert_eq!(pixels[5 * w + 20], 50, "top extension reaches y=10-5=5");
        assert_eq!(pixels[4 * w + 20], 100, "beyond top extension untouched");
    }

    #[test]
    fn highlight_fill_solid_and_flash() {
        let (w, h) = (30usize, 20usize);
        let mut pixels = vec![0u8; w * h];
        let rect = Rect::new(5, 5, 10, 4);
        draw_item_highlight_fill(&mut pixels, w, h, rect, test_edges(), false);
        assert_eq!(pixels[6 * w + 6], 200);
        draw_item_highlight_fill(&mut pixels, w, h, rect, test_edges(), true);
        assert_eq!(pixels[6 * w + 6], 100);
    }

    #[test]
    fn highlight_remap_border_and_glass_interior() {
        let (w, h) = (30usize, 20usize);
        let mut pixels = vec![80u8; w * h];
        let darken = {
            let mut t = [0u8; 256];
            for (i, e) in t.iter_mut().enumerate() {
                *e = (i as u8) / 2;
            }
            t
        };
        let rect = Rect::new(5, 5, 10, 5);
        draw_item_highlight_remap(&mut pixels, w, h, rect, test_edges(), &darken, false);
        assert_eq!(pixels[5 * w + 6], 150, "top border corner color");
        assert_eq!(pixels[6 * w + 7], 40, "interior darkened glass");
        assert_eq!(pixels[9 * w + 6], 100, "bottom border dark color");
    }

    #[test]
    fn underline_clips_to_frame() {
        let (w, h) = (20usize, 10usize);
        let mut pixels = vec![0u8; w * h];
        draw_underline(&mut pixels, w, h, 15, 5, 20, 99);
        assert_eq!(pixels[5 * w + 15], 99);
        assert_eq!(pixels[5 * w + 19], 99);
        // No panic and no write past the right edge.
    }

    #[test]
    fn badge_filename_patches_byte_six() {
        assert_eq!(default_panel_filename(), "PANEL_OB.PCX");
        assert_eq!(badge_panel_filename('1'), "PANEL_1B.PCX");
        assert_eq!(badge_panel_filename('3'), "PANEL_3B.PCX");
    }

    fn test_pcx(
        width: usize,
        height: usize,
        pixels: &[u8],
        palette: [[u8; 3]; 256],
    ) -> cg_asset::pcx::PcxImage {
        cg_asset::pcx::PcxImage {
            width,
            height,
            pixels: pixels.to_vec(),
            palette: Some(Box::new(palette)),
            rle_consumed: 0,
        }
    }

    #[test]
    fn compose_direct_copy_when_resolution_matches() {
        let master = grayscale_palette();
        let blend = cg_render::build_palette_blend_table(&master);
        // Local palette is identity grayscale too, so remap is near-identity.
        let panel = test_pcx(4, 4, &[7u8; 16], grayscale_palette());
        let art = compose_screen_artwork(&panel, None, &master, &blend, 4, 4);
        assert_eq!((art.width, art.height), (4, 4));
        // The oracle matcher halves channels, so grayscale entries 6/7 tie
        // at halved value 3 and the strict scan keeps the lower index.
        assert_eq!(art.pixels, vec![6u8; 16]);
    }

    #[test]
    fn compose_panel_transparency_reveals_background() {
        let master = grayscale_palette();
        let blend = cg_render::build_palette_blend_table(&master);
        let background = test_pcx(4, 4, &[30u8; 16], grayscale_palette());
        let mut panel_pixels = vec![0u8; 16];
        panel_pixels[5] = 90;
        let panel = test_pcx(4, 4, &panel_pixels, grayscale_palette());
        let art = compose_screen_artwork(&panel, Some(&background), &master, &blend, 4, 4);
        assert_eq!(art.pixels[5], 90, "painted panel pixel wins");
        assert_eq!(
            art.pixels[4], 30,
            "transparent panel pixel shows background"
        );
    }

    #[test]
    fn compose_scales_to_target_resolution() {
        let master = grayscale_palette();
        let blend = cg_render::build_palette_blend_table(&master);
        let panel = test_pcx(4, 4, &[50u8; 16], grayscale_palette());
        let art = compose_screen_artwork(&panel, None, &master, &blend, 8, 8);
        assert_eq!((art.width, art.height), (8, 8));
        assert_eq!(art.pixels.len(), 64);
        // Uniform input stays uniform through any scaler.
        assert!(art.pixels.iter().all(|&p| p == 50));
    }
}
