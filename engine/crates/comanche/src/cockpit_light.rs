//! Oracle cockpit directional lighting and tokenized panel compositing.
//!
//! Behavioral source: byte-decoded oracle cockpit-lighting analysis.
//! All arithmetic in this module is integer fixed-point arithmetic. Vector
//! coordinate order is the oracle render order `(x, z, y)`.

use cg_render::Terrain;

/// Oracle midtone brightness curve at `0041836e`, indexed by source channel
/// intensity. The adaptation multiplies this curve by the mission brightness
/// displacement and adds/subtracts its high product byte from the intensity.
pub const PALETTE_ADAPTATION_CURVE: [u8; 256] = [
    0, 15, 21, 25, 28, 31, 33, 35, 37, 39, 40, 42, 43, 45, 46, 47,
    48, 49, 50, 51, 51, 52, 53, 54, 54, 55, 55, 56, 56, 57, 57, 58,
    58, 59, 59, 59, 60, 60, 60, 61, 61, 61, 61, 62, 62, 62, 62, 62,
    63, 63, 63, 63, 63, 63, 63, 63, 63, 64, 64, 64, 64, 64, 64, 64,
    64, 64, 64, 64, 64, 64, 64, 64, 63, 63, 63, 63, 63, 63, 63, 63,
    63, 63, 63, 62, 62, 62, 62, 62, 62, 62, 61, 61, 61, 61, 61, 61,
    60, 60, 60, 60, 60, 59, 59, 59, 59, 59, 58, 58, 58, 58, 57, 57,
    57, 57, 56, 56, 56, 56, 55, 55, 55, 55, 54, 54, 54, 54, 53, 53,
    53, 52, 52, 52, 51, 51, 51, 51, 50, 50, 50, 49, 49, 49, 48, 48,
    48, 47, 47, 47, 46, 46, 46, 45, 45, 45, 44, 44, 43, 43, 43, 42,
    42, 42, 41, 41, 40, 40, 40, 39, 39, 39, 38, 38, 37, 37, 37, 36,
    36, 35, 35, 35, 34, 34, 33, 33, 33, 32, 32, 31, 31, 31, 30, 30,
    29, 29, 28, 28, 28, 27, 27, 26, 26, 25, 25, 25, 24, 24, 23, 23,
    22, 22, 21, 21, 21, 20, 20, 19, 19, 18, 18, 17, 17, 16, 16, 15,
    15, 15, 14, 14, 13, 13, 12, 12, 11, 11, 10, 10, 9, 9, 8, 8,
    7, 7, 6, 6, 5, 5, 4, 4, 3, 3, 2, 2, 1, 1, 0, 0,
];

#[inline]
fn adaptation_channel_scale(value: u8, scale: u8) -> u8 {
    let high = ((value as u16 * scale as u16) >> 8) as u8;
    let doubled = high.wrapping_add(high);
    if high & 128 != 0 {
        255
    } else {
        doubled
    }
}

/// Build the three 256-entry channel adaptation tables produced by oracle
/// `0041b5b1`. `brightness` is the mission header gamma/brightness byte and
/// `rgb` is the mission red/green/blue gain triple.
pub fn build_palette_adaptation_tables(brightness: u8, rgb: [u8; 3]) -> [[u8; 256]; 3] {
    let displacement = brightness.wrapping_sub(128);
    let positive = (displacement as i8) >= 0;
    let factor = if positive {
        displacement.wrapping_add(displacement)
    } else {
        let magnitude = displacement.wrapping_neg();
        let doubled = magnitude.wrapping_add(magnitude);
        doubled.wrapping_sub((magnitude & 128 != 0) as u8)
    };

    let mut tables = [[0u8; 256]; 3];
    for index in 0..256usize {
        let curve_product = PALETTE_ADAPTATION_CURVE[index] as u16 * factor as u16;
        let curve_high = (curve_product >> 8) as u8;
        let base = if positive {
            curve_high.wrapping_add(index as u8)
        } else if (index as u8) < curve_high {
            0
        } else {
            (index as u8).wrapping_sub(curve_high)
        };
        for channel in 0..3 {
            tables[channel][index] = adaptation_channel_scale(base, rgb[channel]);
        }
    }
    tables
}

/// Apply oracle palette adaptation `0041b4ec` to one decoded indexed-image
/// palette. Saturation is applied around the `(r + 2g + b) / 4` luminance in
/// signed fixed-point arithmetic before the three channel lookup tables.
pub fn adapt_palette(
    palette: &[[u8; 3]; 256],
    brightness: u8,
    saturation: u8,
    rgb: [u8; 3],
) -> [[u8; 3]; 256] {
    let tables = build_palette_adaptation_tables(brightness, rgb);
    let mut adapted = [[0u8; 3]; 256];
    for (index, entry) in palette.iter().enumerate() {
        let red = entry[0] as i32;
        let green = entry[1] as i32;
        let blue = entry[2] as i32;
        let luminance = (red + 2 * green + blue) >> 2;
        for channel in 0..3 {
            let component = entry[channel] as i32;
            let adjusted = (((component - luminance) * saturation as i32) >> 7) + luminance;
            let adjusted = adjusted.clamp(0, 255) as usize;
            adapted[index][channel] = tables[channel][adjusted];
        }
    }
    adapted
}

/// Nine fixed cockpit-surface directions, indexed as zone - 1.
pub const SURFACE_VECTORS: [[i32; 3]; 9] = [
    [0, -32_768, 0],
    [32_768, 0, 0],
    [-32_768, 0, 0],
    [0, 0, -32_768],
    [0, 0, 32_768],
    [-23_166, 0, 23_166],
    [23_166, 0, 23_166],
    [-23_166, 0, -23_166],
    [23_166, 0, -23_166],
];

/// One physical 16-bit cockpit token: low byte color/zero key, high byte
/// either lighting zone or skip-minus-one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CockpitToken {
    pub low: u8,
    pub high: u8,
}

impl CockpitToken {
    pub fn opaque(color: u8, zone: u8) -> Self {
        debug_assert_ne!(color, 0);
        CockpitToken {
            low: color,
            high: zone,
        }
    }

    pub fn skip(extra: u8) -> Self {
        CockpitToken {
            low: 0,
            high: extra,
        }
    }
}

/// Packed logical cockpit artwork. The forward panel is scaled and packed at
/// extended height; `extension_pixels` is the oracle clipping adjustment
/// `forward_extra_rows * framebuffer_pitch` and is zero for the other panels.
#[derive(Clone, Debug)]
pub struct CockpitPanel {
    #[allow(dead_code)]
    pub width: usize,
    #[allow(dead_code)]
    pub height: usize,
    pub extension_pixels: usize,
    pub tokens: Vec<CockpitToken>,
}

/// Per-frame cockpit lighting environment and evaluated rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CockpitLighting {
    pub rows: [u8; 10],
    pub diffuse_scale: i32,
    pub ambient_base: i32,
    /// Cockpit-view sun vector in `(x,z,y)` order.
    pub sun_view: [i32; 3],
}

/// Camera/environment inputs consumed by the oracle lighting refresh.
#[derive(Clone, Copy, Debug)]
pub struct CockpitLightingInput<'a> {
    pub sun_pitch_angle: u32,
    pub sun_bearing: u32,
    pub camera_yaw: u32,
    pub camera_pitch: i32,
    pub camera_roll: i32,
    pub camera_x: i64,
    pub camera_y: i64,
    pub camera_z: i64,
    pub terrain_scale_bits: i32,
    /// Little-endian byte image of the oracle 256×256 packed-dword
    /// terrain/occlusion grid. Byte lane 1 of each dword carries shadow data.
    pub occlusion_grid: Option<&'a [u8]>,
    /// The oracle default on MMX-capable machines. The scalar variant is kept
    /// for comparison and for configurations that disable MMX.
    pub use_mmx: bool,
}

/// Byte-exact Sun Slope conversion wiring from `0045585c`, using the already
/// transcribed oracle vector-angle helper `00453c63`.
pub fn sun_pitch_angle(sun_slope: i32, terrain_scale_bits: i32) -> u32 {
    let shift = (terrain_scale_bits as u32).wrapping_sub(15) & 31;
    let run = (1u32 << 27).wrapping_shr(shift) as i32;
    let slope = (sun_slope as u32).wrapping_shl(15) as i32;
    cg_core::helicopter_dynamics::oracle_vector_angle(slope, run).wrapping_neg()
}

/// Forward oracle rotation `004258d5`: roll, then pitch, then yaw. Identity
/// planes are skipped exactly when cosine is `0x7fffffff`.
pub fn forward_rotate(vector: [i32; 3], roll: u32, yaw: u32, pitch: u32) -> [i32; 3] {
    cg_mission::forward_rotate_vector(
        vector,
        cg_mission::RotationTrig::interpolated(roll, pitch, yaw),
    )
}

/// Inverse/transpose oracle rotation `00425993`: inverse yaw, inverse pitch,
/// inverse roll. Identity planes are skipped exactly as in the forward form.
pub fn inverse_rotate(vector: [i32; 3], roll: u32, yaw: u32, pitch: u32) -> [i32; 3] {
    cg_mission::inverse_rotate_vector(
        vector,
        cg_mission::RotationTrig::interpolated(roll, pitch, yaw),
    )
}

/// Oracle unsigned-ratio stepping recurrence. The second x86 division reuses
/// `edx:eax`, so the dividend is `(remainder << 32) + quotient`.
pub fn ratio_parts(numerator: u32, denominator: u32) -> (u32, u32) {
    assert_ne!(denominator, 0);
    let first_quotient = numerator / denominator;
    let remainder = numerator % denominator;
    let second_quotient =
        ((((remainder as u64) << 32) + first_quotient as u64) / denominator as u64) as u32;
    (first_quotient, second_quotient)
}

#[inline]
fn ratio_step(
    accumulator: &mut u32,
    whole_part: &mut u32,
    step_parts: (u32, u32),
) {
    let (next, carry) = accumulator.overflowing_add(step_parts.1);
    *accumulator = next;
    *whole_part = whole_part
        .wrapping_add(step_parts.0)
        .wrapping_add(carry as u32);
}

/// Fixed-point nearest-neighbor scaling recurrence used for `_Z` masks.
/// Returns one source coordinate per output coordinate.
pub fn nearest_scale_axis(source_len: usize, output_len: usize) -> Vec<u32> {
    if output_len == 0 {
        return Vec::new();
    }
    let step_parts = ratio_parts(source_len as u32, output_len as u32);
    let mut accumulator = step_parts.1 >> 1;
    let mut source_coord = 0u32;
    let mut axis = Vec::with_capacity(output_len);
    for _ in 0..output_len {
        axis.push(source_coord);
        ratio_step(&mut accumulator, &mut source_coord, step_parts);
    }
    axis
}

/// Scale the zone channel with the oracle's nearest-neighbor recurrence.
pub fn scale_zone_nearest(
    source: &[u8],
    source_width: usize,
    source_height: usize,
    width: usize,
    height: usize,
) -> Vec<u8> {
    assert_eq!(source.len(), source_width * source_height);
    let x_axis = nearest_scale_axis(source_width, width);
    let y_axis = nearest_scale_axis(source_height, height);
    let mut scaled = vec![0u8; width * height];
    for y in 0..height {
        let source_y = y_axis[y].min(source_height as u32 - 1) as usize;
        for x in 0..width {
            let source_x = x_axis[x].min(source_width as u32 - 1) as usize;
            scaled[y * width + x] = source[source_y * source_width + source_x];
        }
    }
    scaled
}

#[inline]
fn blend_byte(table: &[u8], source: u8, destination: u8) -> u8 {
    table[((source as usize) << 8) | destination as usize]
}

/// Oracle filtered normal-art scaler `004528e0`. The input must already be
/// remapped into the mission/master palette. `blend` is the exact 256×256
/// palette-pair table indexed as `(source << 8) | destination`.
pub fn scale_normal_filtered(
    source: &[u8],
    source_width: usize,
    source_height: usize,
    width: usize,
    height: usize,
    blend: &[u8],
) -> Vec<u8> {
    assert_eq!(source.len(), source_width * source_height);
    assert_eq!(blend.len(), 256 * 256);
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let x_ratio = ratio_parts(source_width as u32, (width as u32).wrapping_mul(2));
    let y_ratio = ratio_parts(source_height as u32, (height as u32).wrapping_mul(2));
    let mut scaled = vec![0u8; width * height];

    let mut y_accumulator = y_ratio.1 >> 1;
    let mut y_index = 0u32;
    let mut current_row_base = 0u32;
    for y in 0..height {
        ratio_step(&mut y_accumulator, &mut y_index, y_ratio);
        let next_row_base = (source_width as u32).wrapping_mul(y_index);
        let row_delta = next_row_base.wrapping_sub(current_row_base);

        let mut x_accumulator = x_ratio.1 >> 1;
        let mut x_index = 0u32;
        for x in 0..width {
            let first_a_index = current_row_base.wrapping_add(x_index) as usize;
            let first_b_index = current_row_base
                .wrapping_add(x_index)
                .wrapping_add(row_delta) as usize;
            let first_a = source.get(first_a_index).copied().unwrap_or(0);
            let first_b = source.get(first_b_index).copied().unwrap_or(0);
            let first_mix = blend_byte(blend, first_b, first_a);
            ratio_step(&mut x_accumulator, &mut x_index, x_ratio);

            let second_a_index = current_row_base.wrapping_add(x_index) as usize;
            let second_b_index = current_row_base
                .wrapping_add(x_index)
                .wrapping_add(row_delta) as usize;
            let second_a = source.get(second_a_index).copied().unwrap_or(0);
            let second_b = source.get(second_b_index).copied().unwrap_or(0);
            let second_mix = blend_byte(blend, second_b, second_a);
            ratio_step(&mut x_accumulator, &mut x_index, x_ratio);

            scaled[x + y * width] = blend_byte(blend, second_mix, first_mix);
        }

        ratio_step(&mut y_accumulator, &mut y_index, y_ratio);
        current_row_base = (source_width as u32).wrapping_mul(y_index);
    }
    scaled
}

/// Pack scaled normal color bytes and zone bytes into the oracle linear token
/// stream. Transparent runs are capped at 256 logical pixels (`extra=255`).
pub fn pack_panel_tokens(normal: &[u8], zones: &[u8]) -> Vec<CockpitToken> {
    assert_eq!(normal.len(), zones.len());
    let mut tokens = Vec::new();
    let mut cursor = 0usize;
    while cursor < normal.len() {
        if normal[cursor] != 0 {
            tokens.push(CockpitToken::opaque(normal[cursor], zones[cursor]));
            cursor += 1;
        } else {
            let mut run = 1usize;
            while cursor + run < normal.len() && normal[cursor + run] == 0 && run < 256 {
                run += 1;
            }
            tokens.push(CockpitToken::skip((run - 1) as u8));
            cursor += run;
        }
    }
    // The oracle compositor consumes physical token pairs. Valid packed art is
    // pair-aligned in memory; preserve that shape with a one-pixel transparent
    // padding token when necessary.
    if tokens.len() & 1 != 0 {
        tokens.push(CockpitToken::skip(0));
    }
    tokens
}

/// Construct a packed panel from independently scaled normal and zone bytes.
pub fn build_panel(
    width: usize,
    height: usize,
    extension_pixels: usize,
    normal: &[u8],
    zones: &[u8],
) -> CockpitPanel {
    assert_eq!(normal.len(), width * height);
    assert_eq!(zones.len(), width * height);
    CockpitPanel {
        width,
        height,
        extension_pixels,
        tokens: pack_panel_tokens(normal, zones),
    }
}

/// Exact byte-lane terrain-shadow coefficient arithmetic from `00428a73`.
/// `shadow_byte` is byte lane 1 of the packed terrain/occlusion dword.
pub fn terrain_shadow_coefficients(
    camera_y: i64,
    shadow_byte: u8,
    terrain_scale_bits: i32,
) -> (i32, i32) {
    let mut diffuse_scale = 160i32;
    let mut ambient_base = 64i32;
    let level_shift = (terrain_scale_bits as u32).wrapping_sub(3) & 31;
    let down_shift = (terrain_scale_bits as u32).wrapping_sub(5) & 31;
    let shadow_level = (shadow_byte as u32).wrapping_shl(level_shift);
    let camera_y32 = camera_y as u32;
    if shadow_level >= camera_y32 {
        let mut occlusion = shadow_level
            .wrapping_sub(camera_y32)
            .wrapping_shr(down_shift);
        occlusion = occlusion.min(160);
        diffuse_scale = 160 - occlusion as i32;
        let mut ambient_drop = occlusion >> 2;
        if ambient_drop >= 20 {
            ambient_drop = 20;
        }
        ambient_base = 64 - ambient_drop as i32;
    }
    (diffuse_scale, ambient_base)
}

/// Oracle 256×256 occlusion-grid byte offset for world x/z coordinates. The
/// addition and masks are byte-address arithmetic exactly as at `00428a73`;
/// no cell-index multiplication or realignment is inserted.
pub fn occlusion_grid_byte_offset(camera_x: i64, camera_z: i64) -> usize {
    let xterm = ((camera_x as u32).wrapping_add(1 << 20) >> 19) & 1_020;
    let zterm = ((camera_z as u32).wrapping_add(1 << 20) >> 11) & 261_120;
    zterm.wrapping_add(xterm) as usize
}

/// Build the little-endian byte image of the oracle fixed 256×256 packed-dword
/// terrain self-shadow grid. The oracle working grid is the mip level with
/// 256×256 cells; shipping 1024×1024 terrain therefore uses mip level 2.
/// Mission terrain construction applies the shadow sweep in place before this
/// serialization step.
pub fn build_terrain_occlusion_grid(terrain: &Terrain) -> Vec<u8> {
    let Some(cells) = terrain
        .mips
        .iter()
        .find(|mip_level| mip_level.len() == 256 * 256)
    else {
        return vec![0u8; 256 * 256 * 4];
    };
    let mut bytes = vec![0u8; 256 * 256 * 4];
    for (index, cell) in cells.iter().enumerate() {
        bytes[index * 4..index * 4 + 4].copy_from_slice(&cell.raw().to_le_bytes());
    }
    bytes
}

#[inline]
fn saturate_i16(value: i32) -> i32 {
    value.clamp(-32_768, 32_767)
}

/// Cockpit diffuse-light evaluation `00428fb0`, with polarity zero and the
/// secondary/specular control term disabled. Returns the final shade row.
pub fn evaluate_light_row(
    normal: [i32; 3],
    light: [i32; 3],
    diffuse_scale: i32,
    ambient_base: i32,
    use_mmx: bool,
) -> u8 {
    let light_dot = if use_mmx {
        let sat_x = saturate_i16(normal[0]);
        let sat_z = saturate_i16(normal[1]);
        let sat_y = saturate_i16(normal[2]);
        let light_x10 = light[0] >> 10;
        let light_z10 = light[1] >> 10;
        let light_y10 = light[2] >> 10;
        sat_x
            .wrapping_mul(light_x10)
            .wrapping_add(sat_z.wrapping_mul(light_z10))
            .wrapping_add(sat_y.wrapping_mul(light_y10))
            >> 22
    } else {
        (((normal[0] as i64 * light[0] as i64) >> 32) as i32)
            .wrapping_add(((normal[1] as i64 * light[1] as i64) >> 32) as i32)
            .wrapping_add(((normal[2] as i64 * light[2] as i64) >> 32) as i32)
    };

    let magnitude = if light_dot < 0 {
        ((light_dot as u32).wrapping_neg()) >> 3
    } else {
        light_dot as u32
    };
    let product = (diffuse_scale as u32).wrapping_mul(magnitude);
    let primary = (ambient_base as u32).wrapping_add(product >> 8).min(255);
    let illum = (2 * primary).min(494);
    ((illum << 5) >> 8) as u8
}

/// Refresh all ten cockpit lighting rows immediately before panel compositing.
pub fn refresh_cockpit_lighting(input: CockpitLightingInput<'_>) -> CockpitLighting {
    let shadow_byte = input
        .occlusion_grid
        .filter(|grid| grid.len() >= 256 * 256 * 4)
        .map(|grid| grid[occlusion_grid_byte_offset(input.camera_x, input.camera_z) + 1])
        .unwrap_or(0);
    let (diffuse_scale, ambient_base) =
        terrain_shadow_coefficients(input.camera_y, shadow_byte, input.terrain_scale_bits);

    let sun_world = forward_rotate(
        [0, -(1 << 24), 0],
        0,
        input.sun_bearing,
        input.sun_pitch_angle,
    );
    let sun_view = inverse_rotate(
        sun_world,
        input.camera_roll as u32,
        input.camera_yaw,
        input.camera_pitch as u32,
    );

    let mut rows = [32u8; 10];
    for zone in 1..=9usize {
        rows[zone] = evaluate_light_row(
            SURFACE_VECTORS[zone - 1],
            sun_view,
            diffuse_scale,
            ambient_base,
            input.use_mmx,
        );
    }
    CockpitLighting {
        rows,
        diffuse_scale,
        ambient_base,
        sun_view,
    }
}

/// Oracle pair-granular cockpit token compositor `004c0964`/`004c096e`.
/// Positions are linear framebuffer indices. `slide` is in rows and normally
/// negative for the forward panel.
#[cfg(test)]
pub fn composite_panel(
    pixels: &mut [u8],
    framebuffer_width: usize,
    framebuffer_height: usize,
    panel: &CockpitPanel,
    shade_table: &[u8],
    lighting_rows: &[u8; 10],
    slide: i32,
) {
    composite_panel_with_coverage(
        pixels,
        framebuffer_width,
        framebuffer_height,
        panel,
        shade_table,
        lighting_rows,
        slide,
        None,
    );
}

/// Coverage-recording form of [`composite_panel`]. The marked bytes mean
/// "the panel token stream wrote this position", even when oracle shading
/// maps the resulting color back to palette index zero.
#[allow(clippy::too_many_arguments)]
pub fn composite_panel_with_coverage(
    pixels: &mut [u8],
    framebuffer_width: usize,
    framebuffer_height: usize,
    panel: &CockpitPanel,
    shade_table: &[u8],
    lighting_rows: &[u8; 10],
    slide: i32,
    mut coverage: Option<&mut [u8]>,
) {
    assert_eq!(pixels.len(), framebuffer_width * framebuffer_height);
    assert!(shade_table.len() >= 64 * 256);
    let mut write_position = slide as i64 * framebuffer_width as i64;
    let mut write_limit = (framebuffer_width * framebuffer_height) as i64;

    let extension_adjust = write_position + panel.extension_pixels as i64;
    if extension_adjust < 0 {
        write_limit += extension_adjust;
    }

    let mut pair_index = 0usize;
    while write_position < 0 {
        let (Some(&first_token), Some(&second_token)) = (
            panel.tokens.get(pair_index),
            panel.tokens.get(pair_index + 1),
        ) else {
            return;
        };
        pair_index += 2;
        let mut write_cursor = write_position;
        if first_token.low == 0 {
            write_cursor += first_token.high as i64;
        }
        if second_token.low == 0 {
            write_cursor += second_token.high as i64;
        }
        write_position = write_cursor + 2;
    }

    while write_position < write_limit {
        let (Some(&first_token), Some(&second_token)) = (
            panel.tokens.get(pair_index),
            panel.tokens.get(pair_index + 1),
        ) else {
            return;
        };
        pair_index += 2;
        let mut write_cursor = write_position;

        if first_token.low != 0 {
            write_shaded(pixels, write_cursor, first_token, shade_table, lighting_rows);
            mark_coverage(&mut coverage, write_cursor);
        } else {
            write_cursor += first_token.high as i64;
        }
        if second_token.low != 0 {
            write_shaded(
                pixels,
                write_cursor + 1,
                second_token,
                shade_table,
                lighting_rows,
            );
            mark_coverage(&mut coverage, write_cursor + 1);
        } else {
            write_cursor += second_token.high as i64;
        }
        write_position = write_cursor + 2;
    }
}

#[inline]
fn mark_coverage(coverage: &mut Option<&mut [u8]>, pixel_position: i64) {
    if pixel_position < 0 {
        return;
    }
    if let Some(coverage) = coverage.as_deref_mut() {
        if let Some(coverage_byte) = coverage.get_mut(pixel_position as usize) {
            *coverage_byte = 1;
        }
    }
}

#[inline]
fn write_shaded(
    pixels: &mut [u8],
    pixel_position: i64,
    token: CockpitToken,
    shade_table: &[u8],
    lighting_rows: &[u8; 10],
) {
    if pixel_position < 0 || pixel_position as usize >= pixels.len() {
        return;
    }
    let row = lighting_rows[(token.high as usize).min(9)] as usize;
    pixels[pixel_position as usize] = shade_table[(row << 8) | token.low as usize];
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity_shade_table() -> Vec<u8> {
        let mut table = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                table[(row << 8) | color] = color as u8;
            }
        }
        table
    }

    #[test]
    fn palette_adaptation_tables_match_c1m2_oracle_curve_arithmetic() {
        let tables = build_palette_adaptation_tables(90, [173, 120, 97]);
        assert_eq!(tables[0][0], 0);
        assert_eq!(tables[0][1], 0);
        assert_eq!(tables[0][64], 60);
        assert_eq!(tables[0][128], 152);
        assert_eq!(tables[0][255], 255);
        assert_eq!(tables[1][64], 42);
        assert_eq!(tables[1][128], 104);
        assert_eq!(tables[1][255], 238);
        assert_eq!(tables[2][64], 34);
        assert_eq!(tables[2][128], 84);
        assert_eq!(tables[2][255], 192);
    }

    #[test]
    fn palette_adaptation_applies_luminance_saturation_before_channel_tables() {
        let mut palette = [[0u8; 3]; 256];
        palette[0] = [0, 255, 0];
        palette[1] = [64, 64, 64];
        palette[2] = [255, 131, 35];
        palette[3] = [52, 52, 52];
        let adapted = adapt_palette(&palette, 90, 129, [173, 120, 97]);
        assert_eq!(adapted[0], [0, 238, 0]);
        assert_eq!(adapted[1], [60, 42, 34]);
        assert_eq!(adapted[2], [255, 106, 12]);
        assert_eq!(adapted[3], [44, 30, 24]);
    }

    #[test]
    fn ratio_parts_reuses_second_division_dividend() {
        assert_eq!(ratio_parts(640, 640), (1, 0));
        assert_eq!(ratio_parts(640, 1280), (0, 0x8000_0000));
        assert_eq!(ratio_parts(100, 30), (3, 0x5555_5555));
    }

    #[test]
    fn nearest_axis_uses_half_initial_fraction_and_wrap_carry() {
        assert_eq!(nearest_scale_axis(4, 4), vec![0, 1, 2, 3]);
        assert_eq!(nearest_scale_axis(4, 2), vec![0, 2]);
        assert_eq!(nearest_scale_axis(2, 4), vec![0, 0, 1, 1]);
    }

    #[test]
    fn filtered_scaler_uses_vertical_then_horizontal_palette_pair_order() {
        let mut blend = vec![0u8; 256 * 256];
        for source in 0..256usize {
            for destination in 0..256usize {
                blend[(source << 8) | destination] = ((source + destination) / 2) as u8;
            }
        }
        // One output pixel from a 2x2 source takes horizontal half-samples
        // xi=0/1 and vertical half-samples from the current/next source rows.
        // Each horizontal sample is vertically blended first, then the two
        // intermediates are blended.
        let source = [10u8, 30, 20, 40];
        let scaled = scale_normal_filtered(&source, 2, 2, 1, 1, &blend);
        assert_eq!(scaled, vec![25]);
    }

    #[test]
    fn token_packing_caps_transparent_runs_and_pairs() {
        let normal = vec![0u8; 257];
        let zones = vec![9u8; 257];
        let tokens = pack_panel_tokens(&normal, &zones);
        assert_eq!(tokens[0], CockpitToken::skip(255));
        assert_eq!(tokens[1], CockpitToken::skip(0));
        assert_eq!(tokens.len() & 1, 0);
    }

    #[test]
    fn compositor_pair_recurrence_matches_documented_positions() {
        let panel = CockpitPanel {
            width: 8,
            height: 1,
            extension_pixels: 0,
            tokens: vec![
                CockpitToken::opaque(0x11, 0),
                CockpitToken::skip(2),
                CockpitToken::opaque(0x22, 0),
                CockpitToken::skip(0),
            ],
        };
        let mut pixels = vec![0u8; 8];
        composite_panel(
            &mut pixels,
            8,
            1,
            &panel,
            &identity_shade_table(),
            &[0x20; 10],
            0,
        );
        assert_eq!(pixels[0], 0x11);
        assert_eq!(pixels[4], 0x22);
        assert_eq!(pixels.iter().filter(|&&pixel| pixel != 0).count(), 2);
    }

    #[test]
    fn compositor_negative_clipping_consumes_whole_pairs() {
        let panel = CockpitPanel {
            width: 3,
            height: 2,
            extension_pixels: 3,
            tokens: vec![
                CockpitToken::skip(1),
                CockpitToken::opaque(0x33, 0),
                CockpitToken::opaque(0x44, 0),
                CockpitToken::skip(0),
            ],
        };
        let mut pixels = vec![0u8; 6];
        composite_panel(
            &mut pixels,
            3,
            2,
            &panel,
            &identity_shade_table(),
            &[0x20; 10],
            -1,
        );
        // pos=-3 and the first skip consumes two logical pixels. Ideal
        // per-token clipping would draw the opaque second token at position 0,
        // but the oracle prologue consumes the whole straddling pair first.
        assert!(pixels.iter().all(|&pixel| pixel != 0x33));
    }

    #[test]
    fn mmx_full_alignment_and_negative_asymmetry_match_spec_rows() {
        // A light vector aligned exactly with a full-amplitude normal gives
        // magnitude near 128, primary near 144, and row 36 in the unshadowed
        // coefficients. Opposing light uses one eighth of that magnitude and
        // lands in row 18.
        // MMX saturates +0x8000 to +0x7fff, so exact positive alignment is
        // one unit below the scalar path's nominal magnitude 128.
        assert_eq!(
            evaluate_light_row([0x8000, 0, 0], [0x1000_000, 0, 0], 0xa0, 0x40, true),
            35
        );
        assert_eq!(
            evaluate_light_row([0x8000, 0, 0], [0x1000_000, 0, 0], 0xa0, 0x40, false),
            36
        );
        assert_eq!(
            evaluate_light_row([-0x8000, 0, 0], [0x1000_000, 0, 0], 0xa0, 0x40, true),
            18
        );
        assert_eq!(
            evaluate_light_row([0, 0x8000, 0], [0x1000_000, 0, 0], 0xa0, 0x40, true),
            16
        );
    }

    #[test]
    fn terrain_shadow_coefficients_cap_diffuse_and_ambient() {
        assert_eq!(terrain_shadow_coefficients(0, 0, 20), (0xa0, 0x40));
        // scale20: byte 8 is 0x100000 world units before the >>15 reduction;
        // at camera height zero occlusion is 0x20, diffuse drops by 32 and
        // ambient by 8.
        assert_eq!(terrain_shadow_coefficients(0, 8, 20), (0x80, 0x38));
        // A deep shadow clamps occlusion at 0xa0 and the ambient drop at 0x14.
        assert_eq!(terrain_shadow_coefficients(0, 0xff, 20), (0, 0x2c));
        // The oracle comparison is unsigned dword arithmetic: a negative
        // camera altitude is a very large unsigned value and skips reduction.
        assert_eq!(terrain_shadow_coefficients(-1, 0xff, 20), (0xa0, 0x40));
    }

    #[test]
    fn terrain_shadow_grid_writes_lane_one_and_preserves_other_lanes() {
        let mut cells = vec![cg_render::TerrainCell(0); 256 * 256];
        cells[0] = cg_render::TerrainCell(0x0100_0077);
        let mut terrain = Terrain::from_packed_level0(256, 20, cells);
        terrain.apply_oracle_shadow_pass(1);
        let grid = build_terrain_occlusion_grid(&terrain);
        // sun_slope=1 makes decay 0x20000. The illuminated peak cell keeps
        // lane 1 clear; one cell downstream the first-pass-primed accumulator
        // is reset to the peak, decays once, and contributes byte 15.
        assert_eq!(grid[0], 0x77);
        assert_eq!(grid[1], 0);
        assert_eq!(grid[4], 0);
        assert_eq!(grid[5], 15);
    }

    #[test]
    fn occlusion_grid_offset_is_byte_exact_and_lane_one_is_sampled() {
        assert_eq!(occlusion_grid_byte_offset(-0x10_0000, -0x10_0000), 0);
        // xterm is shifted only once more before the byte mask, so its low
        // two bits are discarded exactly as in the oracle byte-address chain.
        assert_eq!(occlusion_grid_byte_offset(0, -0x10_0000), 0);
        assert_eq!(occlusion_grid_byte_offset(0x10_0000, -0x10_0000), 4);
        assert_eq!(occlusion_grid_byte_offset(-0x10_0000, 0), 0);
        assert_eq!(occlusion_grid_byte_offset(-0x10_0000, 0x20_0000), 0x400);
        assert_eq!(occlusion_grid_byte_offset(0, 0), 0);
        let mut grid = vec![0u8; 256 * 256 * 4];
        grid[1] = 8;
        let input = CockpitLightingInput {
            sun_pitch_angle: 0,
            sun_bearing: 0,
            camera_yaw: 0,
            camera_pitch: 0,
            camera_roll: 0,
            camera_x: 0,
            camera_y: 0,
            camera_z: 0,
            terrain_scale_bits: 20,
            occlusion_grid: Some(&grid),
            use_mmx: true,
        };
        let lighting = refresh_cockpit_lighting(input);
        assert_eq!(
            (lighting.diffuse_scale, lighting.ambient_base),
            (0x80, 0x38)
        );
    }

    #[test]
    fn compositor_indexes_shade_table_by_dynamic_zone_row() {
        let mut shade = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                shade[(row << 8) | color] = row as u8;
            }
        }
        let panel = CockpitPanel {
            width: 2,
            height: 1,
            extension_pixels: 0,
            tokens: vec![CockpitToken::opaque(0x30, 2), CockpitToken::opaque(0x30, 0)],
        };
        let mut rows = [0x20u8; 10];
        rows[2] = 0x11;
        let mut pixels = vec![0u8; 2];
        composite_panel(&mut pixels, 2, 1, &panel, &shade, &rows, 0);
        assert_eq!(pixels, vec![0x11, 0x20]);
    }

    #[test]
    fn identity_rotation_preserves_input_without_truncation() {
        let vector = [1, -2, 3];
        assert_eq!(forward_rotate(vector, 0, 0, 0), vector);
        assert_eq!(inverse_rotate(vector, 0, 0, 0), vector);
    }

    #[test]
    fn zone_zero_stays_identity_and_all_zones_are_refreshed() {
        let input = CockpitLightingInput {
            sun_pitch_angle: 0,
            sun_bearing: 0,
            camera_yaw: 0,
            camera_pitch: 0,
            camera_roll: 0,
            camera_x: 0,
            camera_y: 0,
            camera_z: 0,
            terrain_scale_bits: 20,
            occlusion_grid: None,
            use_mmx: true,
        };
        let lighting = refresh_cockpit_lighting(input);
        assert_eq!(lighting.rows[0], 0x20);
        // Zero angles keep the oracle base light vector `(0,-0x1000000,0)`
        // unchanged. Zone 1 is exactly aligned with it; the horizontal x/z
        // surface vectors are perpendicular and receive only ambient light.
        // Negative -0x8000 is exactly representable in the MMX saturated
        // word, so this aligned negative/negative case reaches row 36.
        assert_eq!(lighting.rows[1], 36);
        assert_eq!(lighting.rows[2], 16);
        assert_eq!(lighting.rows[3], 16);
        assert!(lighting.rows[1..].iter().all(|&row| row <= 61));
    }

    #[test]
    fn oracle_c1m2_forward_cockpit_rows_match_live_memory() {
        // Inputs and expected rows captured from the paused oracle process in
        // the forward-cockpit C1M2 frame-20 state: DAT_00424274/78 were the
        // unshadowed defaults 0x40/0xa0, DAT_0042427c/80 were the sun angles,
        // DAT_0041be4c/50/54 were the cockpit camera angles, and DAT_00428a30
        // held the ten resulting lighting rows.
        let input = CockpitLightingInput {
            sun_pitch_angle: 0xf51f_ff32,
            sun_bearing: 0xc000_0000,
            camera_yaw: 0x50fc_ff26,
            camera_pitch: 0x0252_05e6,
            camera_roll: 0x005f_9552,
            camera_x: 0,
            camera_y: 0,
            camera_z: 0,
            terrain_scale_bits: 19,
            occlusion_grid: None,
            use_mmx: true,
        };
        let lighting = refresh_cockpit_lighting(input);
        assert_eq!(
            lighting.rows,
            [0x20, 0x12, 0x10, 0x17, 0x14, 0x10, 0x12, 0x10, 0x18, 0x10]
        );
        assert_eq!(
            (lighting.ambient_base, lighting.diffuse_scale),
            (0x40, 0xa0)
        );
    }
}
