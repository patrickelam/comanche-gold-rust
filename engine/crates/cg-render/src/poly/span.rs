use crate::Frame;
use super::diagnostics::{record_poly_stats, triangle_row_clip, triangle_row_owned, TriangleRowClip};
use super::raster::oracle_area_from_xy;
use super::texture::{affine_texture_axis, oracle_texture_index};

/// Scanline triangle fill with per-pixel depth test against the shared
/// u32 depth buffer. Vertex screen coordinates are oracle 8.8 fixed point.
/// Depth is the oracle model: one constant key per triangle, tested as
/// unsigned `key < depthbuf` per pixel - no interpolated z.
pub(crate) fn fill_triangle(
    frame: &mut Frame,
    px: [i64; 3],
    py: [i64; 3],
    pz: [i64; 3],
    uv: [(i64, i64); 3],
    color: u8,
    texture: Option<(&[u8], usize, usize, u8)>,
    key: u32,
    face_flags: u16,
    fog: Option<(&[u8], u8)>,
    shades: Option<[u32; 3]>,
) {
    fill_triangle_impl(frame, px, py, pz, uv, color, texture, key, face_flags, fog, shades, None, None, None);
}

#[inline]
fn fits_i64_exact(value: i128) -> bool {
    value >= i64::MIN as i128 && value <= i64::MAX as i128
}

/// Conservative exactness test for evaluating one affine recurrence in i64.
/// The recurrence seed and both increments must themselves fit i64, and the
/// affine value must fit at every bounding-box corner. Because the function
/// is linear in x/y, its integer lattice extrema occur at corners; if all
/// corners fit, no recurrence addition in the scan can overflow i64. Checked
/// corner evaluation rejects cancellation-through-wrap cases instead of
/// reasoning about them, falling back to the exact i128 path.
fn affine_recurrence_fits_i64(initial: i128, dx: i128, dy: i128, width: i64, height: i64) -> bool {
    if !fits_i64_exact(initial) || !fits_i64_exact(dx) || !fits_i64_exact(dy) {
        return false;
    }
    for xstep in [0i128, width as i128 - 1] {
        for ystep in [0i128, height as i128 - 1] {
            let Some(xterm) = dx.checked_mul(xstep) else { return false };
            let Some(yterm) = dy.checked_mul(ystep) else { return false };
            let Some(at_x) = initial.checked_add(xterm) else { return false };
            let Some(value) = at_x.checked_add(yterm) else { return false };
            if !fits_i64_exact(value) {
                return false;
            }
        }
    }
    true
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fill_triangle_impl(
    frame: &mut Frame,
    px: [i64; 3],
    py: [i64; 3],
    _pz: [i64; 3],
    uv: [(i64, i64); 3],
    color: u8,
    texture: Option<(&[u8], usize, usize, u8)>,
    key: u32,
    face_flags: u16,
    fog: Option<(&[u8], u8)>,
    shades: Option<[u32; 3]>,
    oracle_area_override: Option<u32>,
    point_key: Option<u32>,
    flat_filter_row: Option<u8>,
) {
    let w = frame.width as i64;
    let h = frame.height as i64;
    // Hi-color filter textures and object lighting use the immutable mission
    // shade table whether or not this object receives distance fog. Clone the
    // cheap shared handle once so pixel writes can borrow the frame mutably.
    let frame_shade_table = frame.shade_table.clone();

    // Oracle small-triangle path in `polymgr_triangle_emit_*`: the area
    // calculation is the cross product of the 8.8 screen edges with each
    // product reduced by `shrd ...,9`. The point/collapse bounds are hard-coded
    // in the emitter: cross-area `<= 0x20` is abandoned outright, while
    // `0x21..0x7f` plots one weighted-center texel/color with a depth test and
    // no depth write. Cross-area `>= 0x80` enters the scanline rasterizer.
    // The quality-table values 0x1800/0x0c00/0x0800 at DAT_00424578 are the
    // separate textured-fill detail thresholds copied to DAT_00424560; they do
    // not control point collapse. Treating 0x0800 as the point boundary
    // collapses triangles up to sixteen times larger than the oracle did -
    // exactly the thin trunk/foliage geometry that must remain scanline-fed.
    const POINT_AREA_ABANDON: u32 = 32;
    const POINT_AREA_RASTERIZES: u32 = 128;
    let oracle_area = oracle_area_override.unwrap_or_else(|| oracle_area_from_xy(px, py));
    if oracle_area <= POINT_AREA_ABANDON {
        return;
    }
    if oracle_area < POINT_AREA_RASTERIZES && face_flags & (15 << 7) == 0 {
        record_poly_stats(|stats| stats.point_or_collapse += 1);
        // The hard-coded oracle point path uses the midpoint of the second and
        // third emitted vertices, not the triangle centroid. Its texture probe
        // is the second emitted vertex's UV.
        let sx = (px[1] + px[2]) >> 9;
        let sy = (py[1] + py[2]) >> 9;
        if sx < 0 || sx >= w || sy < 0 || sy >= h {
            return;
        }
        if let Some(clip) = triangle_row_clip() {
            if !triangle_row_owned(clip, sy) {
                return;
            }
        }
        let idx = (sy * w + sx) as usize;
        // The oracle point emitter forms its z-test from the raw camera-z
        // sum even when the face's scanline path would select the 0x0800
        // minimum-z key. `point_key` carries that distinct emitter key;
        // direct scanline callers fall back to their one raster key.
        if point_key.unwrap_or(key) >= frame.depth[idx] {
            return;
        }
        let mut out_color = color;
        if let Some((pixels, tex_w, tex_h, _key)) = texture {
            let texel_index = oracle_texture_index(
                uv[1].0,
                uv[1].1,
                tex_w.trailing_zeros(),
                tex_h.trailing_zeros(),
                false,
            );
            let texel = pixels.get(texel_index).copied().unwrap_or(0);
            if texel == 0 {
                return;
            }
            out_color = texel;
        }
        if let Some(shades) = shades {
            let shade_table = fog
                .map(|(table, _)| table)
                .or_else(|| frame_shade_table.as_ref().map(|table| table.as_slice()))
                .filter(|table| table.len() >= 64 * 256);
            if let Some(table) = shade_table {
                // Oracle point/flat shade base DAT_0041e2f8 is
                // `(2*shade0 + shade1 + shade2) >> 2`, not an arbitrary corner.
                let flat_shade = (shades[0].wrapping_mul(2).wrapping_add(shades[1]).wrapping_add(shades[2])) >> 2;
                let row = ((flat_shade >> 8) as usize).min(63);
                out_color = table[(row << 8) | out_color as usize];
            }
        }
        // Byte-decoded object fillers perform only the lighting-row lookup;
        // they do not apply distance fog as a second palette remap.
        frame.pixels[idx] = out_color;
        record_poly_stats(|stats| stats.pixels_written += 1);
        return;
    }
    if oracle_area < POINT_AREA_RASTERIZES {
        // Deferred blend/filter classes have no small-triangle point plot in
        // the oracle emitter; they fall through the hard-coded ladder as a
        // no-op rather than being promoted to scanline rasterization.
        return;
    }

    // bounding box - 8.8 screen coordinates truncated to integer pixels
    let min_x = ((*px.iter().min().unwrap()) >> 8).max(0);
    let max_x = ((*px.iter().max().unwrap()) >> 8).min(w - 1);
    let mut min_y = ((*py.iter().min().unwrap()) >> 8).max(0);
    let mut max_y = ((*py.iter().max().unwrap()) >> 8).min(h - 1);
    if let Some(TriangleRowClip::Interval { start, end }) = triangle_row_clip() {
        min_y = min_y.max(start);
        max_y = max_y.min(end - 1);
    }
    if min_x > max_x || min_y > max_y {
        return;
    }
    let denom = (px[1] - px[0]) as i128 * (py[2] - py[0]) as i128
        - (px[2] - px[0]) as i128 * (py[1] - py[0]) as i128;
    if denom == 0 {
        return;
    }

    // The two edge functions are affine in screen x/y. Evaluate them once at
    // the bounding-box origin in the original 128-bit form, then advance by
    // their exact integer partial derivatives. Integer addition/multiplication
    // is associative modulo 2^128, so these recurrences produce bit-identical
    // values to the direct expansion at every pixel while removing four
    // 128-bit multiplies per tested pixel.
    let start_x8 = min_x << 8;
    let start_y8 = min_y << 8;
    let initial_w0 = (px[1] - start_x8) as i128 * (py[2] - start_y8) as i128
        - (px[2] - start_x8) as i128 * (py[1] - start_y8) as i128;
    let initial_w1 = (px[2] - start_x8) as i128 * (py[0] - start_y8) as i128
        - (px[0] - start_x8) as i128 * (py[2] - start_y8) as i128;
    let dw0_dx = ((py[1] - py[2]) as i128) << 8;
    let dw0_dy = ((px[2] - px[1]) as i128) << 8;
    let dw1_dx = ((py[2] - py[0]) as i128) << 8;
    let dw1_dy = ((px[0] - px[2]) as i128) << 8;
    let dw2_dx = -dw0_dx - dw1_dx;
    let dw2_dy = -dw0_dy - dw1_dy;
    // w2 is the third barycentric weight. In wrapping integer arithmetic
    // w0+w1+w2 == denom at the origin and the three x/y increments sum to
    // zero, so carrying it as a recurrence is bit-identical to forming
    // `denom-w0-w1` at every pixel while costing one addition instead of two
    // subtractions in the inside test.
    let initial_w2 = denom - initial_w0 - initial_w1;

    let shade_num_at = |s: [u32; 3], weights: [i128; 3]| {
        (s[0] as i128).wrapping_mul(weights[0])
            .wrapping_add((s[1] as i128).wrapping_mul(weights[1]))
            .wrapping_add((s[2] as i128).wrapping_mul(weights[2]))
    };
    let mut shade_num_row = 0i128;
    let mut shade_num_dx = 0i128;
    let mut shade_num_dy = 0i128;
    if let Some(s) = shades {
        shade_num_row = shade_num_at(s, [initial_w0, initial_w1, initial_w2]);
        shade_num_dx = shade_num_at(s, [dw0_dx, dw1_dx, dw2_dx]);
        shade_num_dy = shade_num_at(s, [dw0_dy, dw1_dy, dw2_dy]);
    }

    // Oracle textured fillers are affine in screen space. Apparent
    // perspective correctness in large triangles comes from the emitter's
    // recursive midpoint subdivision, not from a per-pixel 1/z quotient in
    // the scanline filler. Keep num_u, num_v and the barycentric denominator
    // as three exact affine recurrences.
    let uv_terms_at = |weights: [i128; 3]| {
        let mut num_u = 0i128;
        let mut num_v = 0i128;
        for i in 0..3 {
            num_u = num_u.wrapping_add((uv[i].0 as i128).wrapping_mul(weights[i]));
            num_v = num_v.wrapping_add((uv[i].1 as i128).wrapping_mul(weights[i]));
        }
        [num_u, num_v]
    };
    // The third former texture recurrence lane was the barycentric weight
    // sum. It is exactly `denom` forever: the initial weights sum to denom
    // modulo 2^128 and both derivative sums cancel modulo 2^128. Carry only
    // the U/V numerators and use that invariant denominator directly.
    let mut tex_row = [0i128; 2];
    let mut tex_dx = [0i128; 2];
    let mut tex_dy = [0i128; 2];
    if texture.is_some() {
        tex_row = uv_terms_at([initial_w0, initial_w1, initial_w2]);
        tex_dx = uv_terms_at([dw0_dx, dw1_dx, dw2_dx]);
        tex_dy = uv_terms_at([dw0_dy, dw1_dy, dw2_dy]);
    }

    let row_clip = triangle_row_clip();
    let bbox_width = max_x - min_x + 1;
    let bbox_height = max_y - min_y + 1;
    let bbox_pixels = bbox_width * bbox_height;
    let affine_fast_i64 = fits_i64_exact(denom)
        && denom != -1
        && affine_recurrence_fits_i64(initial_w0, dw0_dx, dw0_dy, bbox_width, bbox_height)
        && affine_recurrence_fits_i64(initial_w1, dw1_dx, dw1_dy, bbox_width, bbox_height)
        && affine_recurrence_fits_i64(initial_w2, dw2_dx, dw2_dy, bbox_width, bbox_height)
        && affine_recurrence_fits_i64(shade_num_row, shade_num_dx, shade_num_dy, bbox_width, bbox_height)
        && affine_recurrence_fits_i64(tex_row[0], tex_dx[0], tex_dy[0], bbox_width, bbox_height)
        && affine_recurrence_fits_i64(tex_row[1], tex_dx[1], tex_dy[1], bbox_width, bbox_height);
    let mut inside_pixels = 0u64;
    let mut depth_pass_pixels = 0u64;
    let mut texture_samples = 0u64;
    let mut shade_samples = 0u64;
    let mut pixels_written = 0u64;

    // One scan-conversion body instantiated at i64 for ordinary in-range
    // triangles and at i128 for adversarial/projective extremes. The fast
    // instantiation is selected only after the affine corner proof above;
    // both instantiations therefore evaluate the same integer states and the
    // same truncating divisions bit-for-bit.
    macro_rules! scan_polygon_rows {
        (
            $initial_w0:expr, $initial_w1:expr, $initial_w2:expr,
            $dw0_dx:expr, $dw0_dy:expr, $dw1_dx:expr, $dw1_dy:expr, $dw2_dx:expr, $dw2_dy:expr,
            $shade_num_initial:expr, $shade_num_dx:expr, $shade_num_dy:expr,
            $tex_initial:expr, $tex_dx:expr, $tex_dy:expr,
            $denom:expr
        ) => {{
            let mut w0_row = $initial_w0;
            let mut w1_row = $initial_w1;
            let mut w2_row = $initial_w2;
            let dw0_dx = $dw0_dx;
            let dw0_dy = $dw0_dy;
            let dw1_dx = $dw1_dx;
            let dw1_dy = $dw1_dy;
            let dw2_dx = $dw2_dx;
            let dw2_dy = $dw2_dy;
            let mut shade_num_row = $shade_num_initial;
            let shade_num_dx = $shade_num_dx;
            let shade_num_dy = $shade_num_dy;
            let mut tex_row = $tex_initial;
            let tex_dx = $tex_dx;
            let tex_dy = $tex_dy;
            let denom = $denom;
            for sy in min_y..=max_y {
        if sy != min_y {
            w0_row = w0_row.wrapping_add(dw0_dy);
            w1_row = w1_row.wrapping_add(dw1_dy);
            w2_row = w2_row.wrapping_add(dw2_dy);
            shade_num_row = shade_num_row.wrapping_add(shade_num_dy);
            for i in 0..2 {
                tex_row[i] = tex_row[i].wrapping_add(tex_dy[i]);
            }
        }
        if let Some(clip) = row_clip {
            if !triangle_row_owned(clip, sy) {
                continue;
            }
        }
        let mut w0 = w0_row;
        let mut w1 = w1_row;
        let mut w2 = w2_row;
        let mut shade_num = shade_num_row;
        let mut tex = tex_row;
        let mut idx = (sy * w + min_x) as usize;
        for sx in min_x..=max_x {
            if sx != min_x {
                w0 = w0.wrapping_add(dw0_dx);
                w1 = w1.wrapping_add(dw1_dx);
                w2 = w2.wrapping_add(dw2_dx);
                shade_num = shade_num.wrapping_add(shade_num_dx);
                for i in 0..2 {
                    tex[i] = tex[i].wrapping_add(tex_dx[i]);
                }
                idx += 1;
            }
            let inside = if denom > 0 {
                w0 >= 0 && w1 >= 0 && w2 >= 0
            } else {
                w0 <= 0 && w1 <= 0 && w2 <= 0
            };
            if !inside {
                continue;
            }
            inside_pixels += 1;
            // Visibility test: unsigned shared-depth key < depth buffer.
            if key >= frame.depth[idx] {
                continue;
            }
            depth_pass_pixels += 1;
            // Oracle gouraud shade is a planar screen-space interpolant of
            // vertex +0x28 coordinates (unlike the deliberately
            // perspective-corrected UV approximation above). The table row is
            // the high byte of the interpolated coordinate.
            let shade_coordinate = shades.map(|_| {
                let coordinate = shade_num / denom;
                coordinate.clamp(0, 15_872) as u32
            });
            if shades.is_some() {
                shade_samples += 1;
            }
            let mut sampled_texel = None;
            if let Some(row) = flat_filter_row {
                // Mid-size hi-color triangles reduce their filter-density
                // image to the emitter's weighted-center row rather than
                // interpolating the image or becoming a solid color fill.
                sampled_texel = Some(row);
            } else if let Some((pixels, tex_w, tex_h, _key)) = texture {
                // Oracle textured fillers are affine in screen space. The
                // affine numerator and denominator recurrences are
                // bit-identical to evaluating those weighted sums directly
                // at this pixel.
                texture_samples += 1;
                let num_u = tex[0];
                let num_v = tex[1];
                let den = denom;
                if den == 0 {
                    continue;
                }
                let tu = num_u / den;
                let tv = num_v / den;
                let tx = affine_texture_axis(tu as i128, tex_w);
                let ty = affine_texture_axis(tv as i128, tex_h);
                sampled_texel = Some(pixels[ty * tex_w + tx]);
            }

            let shade_table = fog
                .map(|(table, _)| table)
                .or_else(|| frame_shade_table.as_ref().map(|table| table.as_slice()))
                .filter(|table| table.len() >= 64 * 256);

            // Oracle hi-color/filter-texture fillers (face flag 0x80) are not
            // color-texture painters. Their texel is a primary-shade-table row
            // applied to the EXISTING framebuffer pixel:
            // `fb = L(texel, old)`. They test terrain depth but never write
            // object depth and have no texel-zero hole. This is the rotor-blur
            // mechanism: COM13 is a grayscale filter-density mask, not color art.
            if face_flags & (1 << 7) != 0 && texture.is_some() {
                if let (Some(row), Some(table)) = (sampled_texel, shade_table) {
                    let old = frame.pixels[idx] as usize;
                    frame.pixels[idx] = table[((row as usize) << 8) | old];
                    pixels_written += 1;
                }
                // Without a palette-derived shade table the only faithful
                // indexed-framebuffer fallback is to leave the background
                // unchanged; writing the row byte as a color would be a double
                // semantic error. Either way this path never writes depth.
                continue;
            }

            let zero_texel = texture.is_some() && sampled_texel == Some(0);
            let raw_out_color = sampled_texel.unwrap_or(color);
            let mut out_color = raw_out_color;
            let light_row = shade_coordinate.map(|coordinate| ((coordinate >> 8) as usize).min(63));
            // Oracle object lighting is the first color remap: source texel or
            // flat color through L(gouraud_row,source). The row is the high
            // byte of the interpolated transformed-vertex +0x28 coordinate.
            if !zero_texel {
                if let (Some(row), Some(table)) = (light_row, shade_table) {
                    out_color = table[(row << 8) | out_color as usize];
                }
            }
            // Byte-decoded scanline fillers have exactly one primary-shade
            // lookup for the source color: the object-lighting row. There is
            // no second distance-fog remap in the polygon filler. The fog
            // argument still supplies the shared immutable shade table to
            // pure renderer tests and remains the future input point for the
            // oracle's separate object-distance shade selection.
            let fog_remap = |source: u8| source;

            // Byte-exact deferred blend classes. B(s,d) is the 64 KiB
            // palette-pair table indexed `(s << 8) + d`:
            // 0x400 = B(t,old) once, 0x200 = B(t,B(t,old)),
            // 0x600 = B(B(t,old),old). None of these fillers writes depth;
            // textured texel zero is a true skip.
            let blend_class = face_flags & (3 << 9);
            if blend_class != 0 {
                if zero_texel {
                    continue;
                }
                if let Some(blend) = frame.blend_table.as_ref().filter(|table| table.len() >= 1 << 16) {
                    let source = fog_remap(out_color);
                    let old = frame.pixels[idx];
                    let b = |s: u8, d: u8| blend[((s as usize) << 8) | d as usize];
                    frame.pixels[idx] = match blend_class {
                        512 => b(source, b(source, old)),
                        1024 => b(source, old),
                        1536 => b(b(source, old), old),
                        _ => source,
                    };
                    pixels_written += 1;
                } else {
                    // No palette is available in pure renderer tests. Ordered
                    // 2x2 screen-door coverage at the documented approximate
                    // weights (3/4, 1/2, 1/4 source) is closer than the old
                    // opaque write and keeps the no-table fallback honest.
                    let coverage = match blend_class {
                        512 => 750,
                        1024 => 500,
                        1536 => 250,
                        _ => 1000,
                    };
                    let phase = ((sx & 1) + ((sy & 1) << 1)) as i64 * 250 + 125;
                    if phase >= coverage {
                        continue;
                    }
                    frame.pixels[idx] = fog_remap(out_color);
                    pixels_written += 1;
                }
                continue;
            }

            // Class 0x100 is a shade/filter mode rather than palette-pair
            // alpha: nonzero texels select the source, while zero texels pass
            // the existing background through the row. These fillers do not
            // write depth in the normal flat/untextured forms implemented here.
            if face_flags & (1 << 8) != 0 {
                let old = frame.pixels[idx];
                let mut source = if texture.is_some() && !zero_texel { raw_out_color } else { old };
                // In the 0x100 filter family the lighting row itself is the
                // lookup row; zero texels filter the existing background
                // through that same row rather than punching a hole.
                if let (Some(row), Some(table)) = (light_row, shade_table) {
                    source = table[(row << 8) | source as usize];
                }
                frame.pixels[idx] = fog_remap(source);
                pixels_written += 1;
                continue;
            }

            if zero_texel {
                continue;
            }
            // Ordinary fillers write the constant object depth key for every
            // nonzero texel/color they plot.
            frame.depth[idx] = key;
            frame.pixels[idx] = fog_remap(out_color);
            pixels_written += 1;
        }
            }
        }};
    }

    if affine_fast_i64 {
        scan_polygon_rows!(
            initial_w0 as i64,
            initial_w1 as i64,
            initial_w2 as i64,
            dw0_dx as i64,
            dw0_dy as i64,
            dw1_dx as i64,
            dw1_dy as i64,
            dw2_dx as i64,
            dw2_dy as i64,
            shade_num_row as i64,
            shade_num_dx as i64,
            shade_num_dy as i64,
            tex_row.map(|value| value as i64),
            tex_dx.map(|value| value as i64),
            tex_dy.map(|value| value as i64),
            denom as i64
        );
    } else {
        scan_polygon_rows!(
            initial_w0,
            initial_w1,
            initial_w2,
            dw0_dx,
            dw0_dy,
            dw1_dx,
            dw1_dy,
            dw2_dx,
            dw2_dy,
            shade_num_row,
            shade_num_dx,
            shade_num_dy,
            tex_row,
            tex_dx,
            tex_dy,
            denom
        );
    }
    record_poly_stats(|stats| {
        stats.bbox_pixels += bbox_pixels as u64;
        stats.inside_pixels += inside_pixels;
        stats.depth_pass_pixels += depth_pass_pixels;
        stats.texture_samples += texture_samples;
        stats.shade_samples += shade_samples;
        stats.pixels_written += pixels_written;
    });
}
