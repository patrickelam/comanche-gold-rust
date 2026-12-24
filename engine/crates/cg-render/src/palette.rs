//! Oracle palette interpolation, nearest-match, shade, and blend tables.
//!
//! Spec: `docs/specs/environment-spec.md` §7.3–§7.5. All arithmetic is
//! integer fixed-point/table arithmetic; no floating point is used at runtime
//! or table-generation time.

/// Gamma-space to linear-light table, byte-exactly equivalent to
/// `round(255 * (x/255)^(5/4))`.
///
/// Algebraically the value is the rounded fourth root of `x^5 / 255`.
/// The table is generated at compile time by comparing against exact integer
/// half-integer fourth powers, so no floating-point rounding mode can affect
/// the result.
pub const GAMMA_LINEAR: [u8; 256] = build_gamma_linear();

/// Linear-light to gamma-space table, byte-exactly equivalent to
/// `round(255 * (x/255)^(4/5))`.
///
/// Algebraically the value is the rounded fifth root of `255 * x^4`.
/// As with [`GAMMA_LINEAR`], the table is exact integer arithmetic.
pub const GAMMA_INVERSE: [u8; 256] = build_gamma_inverse();

const fn build_gamma_linear() -> [u8; 256] {
    let mut out = [0u8; 256];
    let mut x = 0usize;
    while x < 256 {
        let xu = x as u64;
        let value16 = 16 * xu * xu * xu * xu * xu;
        let mut n = 0u64;
        while n < 255 {
            let twice_plus_one = 2 * n + 1;
            let upper = twice_plus_one * twice_plus_one * twice_plus_one * twice_plus_one * 255;
            if value16 < upper {
                break;
            }
            n += 1;
        }
        out[x] = n as u8;
        x += 1;
    }
    out
}

const fn build_gamma_inverse() -> [u8; 256] {
    let mut out = [0u8; 256];
    let mut x = 0usize;
    while x < 256 {
        let xu = x as u64;
        let value32 = 32 * 255 * xu * xu * xu * xu;
        let mut n = 0u64;
        while n < 255 {
            let twice_plus_one = 2 * n + 1;
            let upper = twice_plus_one
                * twice_plus_one
                * twice_plus_one
                * twice_plus_one
                * twice_plus_one;
            if value32 < upper {
                break;
            }
            n += 1;
        }
        out[x] = n as u8;
        x += 1;
    }
    out
}

/// Oracle midtone brightness curve at `0041836e`, indexed by source channel
/// intensity. Mission brightness adaptation multiplies this curve by the
/// signed brightness displacement and adds or subtracts its high product byte
/// from the intensity before applying the per-channel gain multipliers.
pub const PALETTE_ADAPTATION_CURVE: [u8; 256] = [
    0, 15, 21, 25, 28, 31, 33, 35,
    37, 39, 40, 42, 43, 45, 46, 47,
    48, 49, 50, 51, 51, 52, 53, 54,
    54, 55, 55, 56, 56, 57, 57, 58,
    58, 59, 59, 59, 60, 60, 60, 61,
    61, 61, 61, 62, 62, 62, 62, 62,
    63, 63, 63, 63, 63, 63, 63, 63,
    63, 64, 64, 64, 64, 64, 64, 64,
    64, 64, 64, 64, 64, 64, 64, 64,
    63, 63, 63, 63, 63, 63, 63, 63,
    63, 63, 63, 62, 62, 62, 62, 62,
    62, 62, 61, 61, 61, 61, 61, 61,
    60, 60, 60, 60, 60, 59, 59, 59,
    59, 59, 58, 58, 58, 58, 57, 57,
    57, 57, 56, 56, 56, 56, 55, 55,
    55, 55, 54, 54, 54, 54, 53, 53,
    53, 52, 52, 52, 51, 51, 51, 51,
    50, 50, 50, 49, 49, 49, 48, 48,
    48, 47, 47, 47, 46, 46, 46, 45,
    45, 45, 44, 44, 43, 43, 43, 42,
    42, 42, 41, 41, 40, 40, 40, 39,
    39, 39, 38, 38, 37, 37, 37, 36,
    36, 35, 35, 35, 34, 34, 33, 33,
    33, 32, 32, 31, 31, 31, 30, 30,
    29, 29, 28, 28, 28, 27, 27, 26,
    26, 25, 25, 25, 24, 24, 23, 23,
    22, 22, 21, 21, 21, 20, 20, 19,
    19, 18, 18, 17, 17, 16, 16, 15,
    15, 15, 14, 14, 13, 13, 12, 12,
    11, 11, 10, 10, 9, 9, 8, 8,
    7, 7, 6, 6, 5, 5, 4, 4,
    3, 3, 2, 2, 1, 1, 0, 0,
];

#[inline]
fn adaptation_channel_scale(value: u8, scale: u8) -> u8 {
    let high = ((value as u16 * scale as u16) >> 8) as u8;
    let doubled = high.wrapping_add(high);
    if high & (1 << 7) != 0 { u8::MAX } else { doubled }
}

/// Build the three 256-entry channel adaptation tables produced by oracle
/// `0041b5b1`. `brightness` is the mission header gamma/brightness byte and
/// `rgb` is the mission red/green/blue gain triple.
pub fn build_palette_adaptation_tables(
    brightness: u8,
    rgb: [u8; 3],
) -> [[u8; 256]; 3] {
    let displacement = brightness.wrapping_sub(128);
    let positive = (displacement as i8) >= 0;
    let factor = if positive {
        displacement.wrapping_add(displacement)
    } else {
        let magnitude = displacement.wrapping_neg();
        let doubled = magnitude.wrapping_add(magnitude);
        doubled.wrapping_sub((magnitude & (1 << 7) != 0) as u8)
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

#[inline]
fn adapt_color_with_tables(
    color: [u8; 3],
    saturation: u8,
    tables: &[[u8; 256]; 3],
) -> [u8; 3] {
    let r = color[0] as i32;
    let g = color[1] as i32;
    let b = color[2] as i32;
    let luminance = (r + 2 * g + b) >> 2;
    let mut out = [0u8; 3];
    for channel in 0..3 {
        let component = color[channel] as i32;
        let adjusted = (((component - luminance) * saturation as i32) >> 7) + luminance;
        let adjusted = adjusted.clamp(0, u8::MAX as i32) as usize;
        out[channel] = tables[channel][adjusted];
    }
    out
}

/// Apply oracle palette adaptation `0041b4f1` to one RGB color. This is the
/// same transform used for decoded indexed-image palettes, flat-face color
/// probes, and fixed effect color probes before nearest-color negotiation
/// into the mission master palette.
pub fn adapt_color(
    color: [u8; 3],
    brightness: u8,
    saturation: u8,
    rgb: [u8; 3],
) -> [u8; 3] {
    let tables = build_palette_adaptation_tables(brightness, rgb);
    adapt_color_with_tables(color, saturation, &tables)
}

/// Apply oracle palette adaptation `0041b4ec` to one decoded indexed-image
/// palette. Saturation is applied around the truncating `(r + 2g + b) >> 2`
/// luminance in signed fixed-point arithmetic before the three channel lookup
/// tables. This is the per-image transform applied after indexed-image decode
/// and before nearest-color negotiation into the mission master palette.
pub fn adapt_palette(
    palette: &[[u8; 3]; 256],
    brightness: u8,
    saturation: u8,
    rgb: [u8; 3],
) -> [[u8; 3]; 256] {
    let tables = build_palette_adaptation_tables(brightness, rgb);
    let mut out = [[0u8; 3]; 256];
    for (index, entry) in palette.iter().enumerate() {
        out[index] = adapt_color_with_tables(*entry, saturation, &tables);
    }
    out
}

/// Install the protected SKYGRAD ramp in the oracle's literal sky-byte slots.
///
/// SKYGRAD palette entries 0..15 become runtime palette indices 1..16. This
/// is the protected-insertion primitive the dynamic palette negotiator must
/// preserve; unprotected palette reduction/reordering is outside the renderer.
pub fn insert_protected_sky_ramp(
    runtime_palette: &mut [[u8; 3]; 256],
    skygrad_palette: &[[u8; 3]; 256],
) {
    for entry in 0..16usize {
        runtime_palette[entry + 1] = skygrad_palette[entry];
    }
}

#[derive(Clone, Copy, Debug)]
struct HalvedEntry {
    r: u8,
    g: u8,
    b: u8,
    index: u8,
}

/// Oracle nearest-palette matcher.
///
/// The oracle halves all channels, selection-sorts palette entries 1..255 by
/// green while carrying their original indices, then expands outward from the
/// target green position. Entry zero is excluded from matching.
#[derive(Clone, Debug)]
pub struct PaletteMatcher {
    entries: [HalvedEntry; 256],
    green_first: [u8; 128],
}

impl PaletteMatcher {
    pub fn new(palette: &[[u8; 3]; 256]) -> Self {
        let mut entries = [HalvedEntry { r: 0, g: 0, b: 0, index: 0 }; 256];
        for (index, rgb) in palette.iter().enumerate() {
            entries[index] = HalvedEntry {
                r: rgb[0] >> 1,
                g: rgb[1] >> 1,
                b: rgb[2] >> 1,
                index: index as u8,
            };
        }

        // Oracle 00417620 copies the halved bytes of snapshot entry 254 over
        // entry 255 before sorting, so the matcher sees a duplicate of the
        // last negotiated color in place of the white terminator slot. The
        // index byte is copied too (DAT_0041759f = DAT_0041759e), so slot
        // 255 is a full duplicate of slot 254.
        entries[255] = entries[254];

        // The oracle performs a selection sort over positions 1..255 with a
        // strict less-than minimum update. Reproduce that ordering rather
        // than using a library sort: equal-green tie order is observable in
        // nearest-match ties because the scan update is itself strict.
        for position in 1..=254usize {
            let mut best = position;
            for candidate in position..=255usize {
                if entries[candidate].g < entries[best].g {
                    best = candidate;
                }
            }
            entries.swap(position, best);
        }

        // DAT_004175a0 equivalent: for each halved green value, the first
        // sorted position whose green is that value or greater. Position 255
        // is the terminal sentinel once the scan reaches it; it is not skipped
        // for still-larger target greens.
        let mut green_first = [255u8; 128];
        let mut position = 1usize;
        for green in 0..128u8 {
            while position != 255 && entries[position].g < green {
                position += 1;
            }
            green_first[green as usize] = position as u8;
        }

        PaletteMatcher { entries, green_first }
    }

    /// Find the nearest nonzero palette index using the oracle's perceptual
    /// weighted squared error over halved channels. Red, green, and blue
    /// weights are 30², 45², and 25² respectively.
    pub fn nearest(&self, rgb: [u8; 3]) -> u8 {
        let target_r = rgb[0] >> 1;
        let target_g = rgb[1] >> 1;
        let target_b = rgb[2] >> 1;

        #[inline]
        fn channel_error(candidate: u8, target: u8, weight: i32) -> u32 {
            // Halved channels span 0..127, so their true signed difference is
            // exactly the sign extension of the oracle's modulo-byte index.
            let delta = candidate.wrapping_sub(target) as i8 as i32;
            let weighted = delta * weight;
            (weighted * weighted) as u32
        }

        let first = self.green_first[target_g as usize];
        let mut down = first;
        let mut up = first.wrapping_add(1);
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
                    up = up.wrapping_add(1);
                }
            }
        }

        self.entries[best_position as usize].index
    }
}

#[inline]
fn shade_mix_channel(source: u8, tint: u8, tint_weight: u32) -> u8 {
    let source_weight = 255 - tint_weight;
    let tint_linear = (GAMMA_LINEAR[tint as usize] as u32 * tint_weight) >> 8;
    let source_linear = (GAMMA_LINEAR[source as usize] as u32 * source_weight) >> 8;
    GAMMA_INVERSE[((source_linear + tint_linear) & (u8::MAX as u32)) as usize]
}

fn write_shade_row(
    table: &mut [u8],
    row: usize,
    tint: [u8; 3],
    palette: &[[u8; 3]; 256],
    matcher: &PaletteMatcher,
) {
    if row == 32 {
        for index in 0..256usize {
            table[(row << 8) | index] = index as u8;
        }
        return;
    }

    let weight = (row as i32 - 32).unsigned_abs() * 8 - 1;
    table[row << 8] = 0;
    for index in 1..256usize {
        let source = palette[index];
        let mixed = [
            shade_mix_channel(source[0], tint[0], weight),
            shade_mix_channel(source[1], tint[1], weight),
            shade_mix_channel(source[2], tint[2], weight),
        ];
        table[(row << 8) | index] = matcher.nearest(mixed);
    }
}

/// Build the oracle primary 64×256 shade table. Rows 0x00..0x1f dim toward
/// black, row 0x20 is identity, and rows 0x21..0x3f haze toward `haze`.
pub fn build_primary_shade_table(palette: &[[u8; 3]; 256], haze: [u8; 3]) -> Vec<u8> {
    let matcher = PaletteMatcher::new(palette);
    let mut table = vec![0u8; 64 * 256];
    for row in 0..64usize {
        let tint = if row < 32 { [0, 0, 0] } else { haze };
        write_shade_row(&mut table, row, tint, palette, &matcher);
    }
    table
}

/// Build the oracle secondary 64×256 shade table. Only row 0x20 (identity)
/// and upper haze rows 0x21..0x3f are populated; lower rows remain zero.
pub fn build_secondary_shade_table(palette: &[[u8; 3]; 256], haze: [u8; 3]) -> Vec<u8> {
    let matcher = PaletteMatcher::new(palette);
    let mut table = vec![0u8; 64 * 256];
    for row in 32..64usize {
        write_shade_row(&mut table, row, haze, palette, &matcher);
    }
    table
}

/// Build the oracle 64 KiB palette-pair translucency table, indexed as
/// `B(source, destination) = table[(source << 8) | destination]`.
pub fn build_palette_blend_table(palette: &[[u8; 3]; 256]) -> Vec<u8> {
    let matcher = PaletteMatcher::new(palette);
    build_palette_blend_table_with_matcher(palette, &matcher)
}

/// Matcher-supplied variant of [`build_palette_blend_table`], for callers
/// building several tables against the same final palette.
pub fn build_palette_blend_table_with_matcher(
    palette: &[[u8; 3]; 256],
    matcher: &PaletteMatcher,
) -> Vec<u8> {
    let mut table = vec![0u8; 256 * 256];

    // The oracle walks the upper triangle: destination fixed in the outer
    // loop, source running from destination through 255. Both orientations
    // are written from that single evaluation, with the oracle's asymmetric
    // endpoint-collapse correction on the reversed write.
    for destination in 0..256usize {
        let destination_linear = [
            GAMMA_LINEAR[palette[destination][0] as usize] as u16,
            GAMMA_LINEAR[palette[destination][1] as usize] as u16,
            GAMMA_LINEAR[palette[destination][2] as usize] as u16,
        ];
        for source in destination..256usize {
            let blend = if destination == 0 {
                source as u8
            } else if source == 0 || source == destination {
                destination as u8
            } else {
                let mut mixed = [0u8; 3];
                for channel in 0..3usize {
                    let source_linear = GAMMA_LINEAR[palette[source][channel] as usize] as u16;
                    let linear_avg = (source_linear + destination_linear[channel] + 1) >> 1;
                    mixed[channel] = GAMMA_INVERSE[linear_avg as usize];
                }
                matcher.nearest(mixed)
            };

            table[(source << 8) | destination] = blend;
            let reversed = if blend == source as u8 {
                destination as u8
            } else if blend == destination as u8 {
                source as u8
            } else {
                blend
            };
            table[(destination << 8) | source] = reversed;
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grayscale_palette() -> [[u8; 3]; 256] {
        let mut palette = [[0u8; 3]; 256];
        for index in 0..256usize {
            palette[index] = [index as u8, index as u8, index as u8];
        }
        palette
    }

    #[test]
    fn gamma_tables_have_exact_integer_reference_values() {
        assert_eq!(GAMMA_LINEAR[0], 0);
        assert_eq!(GAMMA_LINEAR[128], 108);
        assert_eq!(GAMMA_LINEAR[255], 255);
        assert_eq!(GAMMA_INVERSE[0], 0);
        assert_eq!(GAMMA_INVERSE[128], 147);
        assert_eq!(GAMMA_INVERSE[255], 255);
        for index in 1..256usize {
            assert!(GAMMA_LINEAR[index] >= GAMMA_LINEAR[index - 1]);
            assert!(GAMMA_INVERSE[index] >= GAMMA_INVERSE[index - 1]);
        }
    }

    #[test]
    fn palette_adaptation_tables_match_oracle_curve_arithmetic() {
        let tables = build_palette_adaptation_tables(90, [173, 120, 97]);
        assert_eq!(tables[0][0], 0);
        assert_eq!(tables[0][1], 0);
        assert_eq!(tables[0][64], 60);
        assert_eq!(tables[0][128], 152);
        assert_eq!(tables[1][128], 104);
        assert_eq!(tables[2][128], 84);
    }

    #[test]
    fn palette_adaptation_tables_match_c1m4_night_values() {
        let tables = build_palette_adaptation_tables(120, [40, 160, 40]);
        assert_eq!(tables[0][128], 38);
        assert_eq!(tables[1][128], 156);
        assert_eq!(tables[2][128], 38);
        assert_eq!(tables[0][255], 78);
        assert_eq!(tables[1][255], 255);
        assert_eq!(tables[2][255], 78);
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
    fn single_color_adaptation_matches_c1m4_night_green_cast() {
        assert_eq!(adapt_color([69, 69, 69], 120, 64, [40, 160, 40]), [20, 80, 20]);
        assert_eq!(adapt_color([140, 36, 8], 120, 64, [40, 160, 40]), [28, 52, 8]);
    }

    #[test]
    fn protected_sky_insertion_uses_literal_slots() {
        let mut runtime = [[0u8; 3]; 256];
        let mut skygrad = [[0u8; 3]; 256];
        for entry in 0..16usize {
            skygrad[entry] = [entry as u8, 100 + entry as u8, 200 - entry as u8];
        }
        insert_protected_sky_ramp(&mut runtime, &skygrad);
        for entry in 0..16usize {
            assert_eq!(runtime[entry + 1], skygrad[entry]);
        }
    }

    #[test]
    fn perceptual_match_excludes_zero_and_weights_green_above_red() {
        let mut palette = [[0u8; 3]; 256];
        palette[1] = [124, 100, 100];
        palette[2] = [100, 120, 100];
        for index in 3..256usize {
            palette[index] = [240, 240, 240];
        }
        let matcher = PaletteMatcher::new(&palette);
        // Halved channel deltas are red 12 versus green 10. Unweighted error
        // would prefer the green candidate (100 < 144); oracle weights prefer
        // the red candidate because (30·12)² < (45·10)².
        assert_eq!(matcher.nearest([100, 100, 100]), 1);
    }

    #[test]
    fn primary_shade_identity_row_is_exact() {
        let palette = grayscale_palette();
        let table = build_primary_shade_table(&palette, [200, 210, 220]);
        for index in 0..256usize {
            assert_eq!(table[(0x20 << 8) | index], index as u8);
        }
        assert_eq!(table[1 << 8], 0, "nonidentity rows preserve key zero");
    }

    #[test]
    fn blend_table_has_oracle_zero_cases_and_cross_write_collapse() {
        let palette = grayscale_palette();
        let table = build_palette_blend_table(&palette);
        assert_eq!(table[(100 << 8) | 0], 100);
        assert_eq!(table[0 << 8], 0);
        assert_eq!(table[(37 << 8) | 37], 37);
        assert_eq!(table[(0 << 8) | 100], 0, "the reverse write inherits endpoint-collapse correction");
    }
}
