use crate::Frame;
use super::diagnostics::record_poly_stats;
use super::projection::{oracle_project_camera_point, x86_shl32};
use super::span::fill_triangle_impl;
use super::texture::oracle_texture_index;
use super::{OracleTriVertex, PolyCamera};

/// Object-detail quality row used by the oracle capture profile. The menu
/// shell default for DAT_0041262e is quality index 1. The four parallel
/// tables at 0042456c/78/84/90 therefore select:
/// area subdivision threshold 0x60000, mip-flat threshold 0x0c00,
/// depth-span shift 3, and recursion-depth cap 4.
pub(super) const OBJECT_AREA_SUBDIVIDE_THRESHOLD: u32 = 393_216;
pub(super) const OBJECT_MIP_FLAT_THRESHOLD: u32 = 3_072;
pub(super) const OBJECT_SUBDIVISION_DEPTH_SHIFT: u32 = 3;
pub(super) const OBJECT_SUBDIVISION_DEPTH_CAP: u32 = 4;

#[inline]
fn shrd_product_i32(first: i32, second: i32, shift_count: u32) -> i32 {
    let product = (first as i64).wrapping_mul(second as i64);
    (((product as u64) >> (shift_count & 31)) as u32) as i32
}

/// Initial-emitter area quantization from 00424be4: each 32×32 product is
/// reduced by SHRD 16, the low-dword difference is taken, negative values are
/// negated for the accepted double-sided case, and the result is shifted <<7.
pub(super) fn oracle_initial_area(vertices: &[OracleTriVertex; 3]) -> u32 {
    let screen_x = vertices.map(|v| v.screen.0 as i32);
    let screen_y = vertices.map(|v| v.screen.1 as i32);
    let area_term_a = shrd_product_i32(
        screen_y[1].wrapping_sub(screen_y[0]),
        screen_x[2].wrapping_sub(screen_x[0]),
        16,
    );
    let area_term_b = shrd_product_i32(
        screen_x[1].wrapping_sub(screen_x[0]),
        screen_y[2].wrapping_sub(screen_y[0]),
        16,
    );
    let signed_area = area_term_a.wrapping_sub(area_term_b);
    let area_magnitude =
        if signed_area < 0 { signed_area.wrapping_neg() } else { signed_area };
    (area_magnitude as u32).wrapping_shl(7)
}

/// Recursive-emitter area quantization from 00424d3e: SHRD 9 per product and
/// no <<7. The absolute-value sequence is the oracle's one's-complement form
/// `(x ^ (x >> 31))`, deliberately one less than true magnitude for negative
/// inputs.
fn oracle_recursive_area(vertices: &[OracleTriVertex; 3]) -> u32 {
    let screen_x = vertices.map(|v| v.screen.0 as i32);
    let screen_y = vertices.map(|v| v.screen.1 as i32);
    let area_term_a = shrd_product_i32(
        screen_y[1].wrapping_sub(screen_y[0]),
        screen_x[2].wrapping_sub(screen_x[0]),
        9,
    );
    let area_term_b = shrd_product_i32(
        screen_y[2].wrapping_sub(screen_y[0]),
        screen_x[1].wrapping_sub(screen_x[0]),
        9,
    );
    let signed_area = area_term_b.wrapping_sub(area_term_a);
    let sign = signed_area >> 31;
    (signed_area ^ sign) as u32
}

#[inline]
pub(super) fn oracle_area_from_xy(screen_x: [i64; 3], screen_y: [i64; 3]) -> u32 {
    let vertices = [
        OracleTriVertex { cam: (0, 0, 0), screen: (screen_x[0], screen_y[0], 0), uv: (0, 0), shade: 0 },
        OracleTriVertex { cam: (0, 0, 0), screen: (screen_x[1], screen_y[1], 0), uv: (0, 0), shade: 0 },
        OracleTriVertex { cam: (0, 0, 0), screen: (screen_x[2], screen_y[2], 0), uv: (0, 0), shade: 0 },
    ];
    oracle_recursive_area(&vertices)
}

#[inline]
fn midpoint_i32(first: i64, second: i64) -> i64 {
    ((first as i32).wrapping_add(second as i32) >> 1) as i64
}

#[inline]
pub(super) fn scaled_depth_key(source: u64, depth_scale: u32) -> u32 {
    // Keep the product wide enough for enhanced-range positive camera depths.
    // `u32::MAX` is reserved for sky/empty depth, so finite object keys clamp
    // one lane below it rather than aliasing the sentinel.
    let scaled = ((source as u128) * (depth_scale as u128)) >> 32;
    scaled.min((u32::MAX - 1) as u128) as u32
}

#[inline]
fn positive_depth_source(value: i64) -> u64 {
    // Near clipping normally prevents nonpositive camera z from reaching the
    // emitter. If a degenerate input does arrive, keep it maximally far rather
    // than wrapping it into a near key.
    if value <= 0 { u64::MAX } else { value as u64 }
}

fn subdivided_depth_key(
    vertices: &[OracleTriVertex; 3],
    face_flags: u16,
    depth_scale: u32,
) -> u32 {
    let camera_z = vertices.map(|v| v.cam.2);
    let source = if face_flags & (1 << 11) != 0 {
        positive_depth_source(camera_z[0].min(camera_z[1]).min(camera_z[2])).saturating_mul(3)
    } else {
        positive_depth_source(camera_z[0].saturating_add(camera_z[1]).saturating_add(camera_z[2]))
    };
    scaled_depth_key(source, depth_scale)
}

/// Tiny point plots use the unmodified camera-z sum even for faces whose
/// scanline rasterizer selects the 0x0800 minimum-z key. This is a separate
/// hard-coded path in both oracle emitters, not a small version of the span
/// filler key selection.
fn subdivided_point_depth_key(vertices: &[OracleTriVertex; 3], depth_scale: u32) -> u32 {
    let camera_z = vertices.map(|v| v.cam.2);
    scaled_depth_key(
        positive_depth_source(
            camera_z[0].saturating_add(camera_z[1]).saturating_add(camera_z[2]),
        ),
        depth_scale,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_oracle_leaf(
    frame: &mut Frame,
    vertices: &[OracleTriVertex; 3],
    oracle_area: u32,
    color: u8,
    texture: Option<(&[u8], usize, usize, u8)>,
    face_flags: u16,
    depth_scale: u32,
    fog: Option<(&[u8], u8)>,
) {
    let shades = vertices.map(|v| v.shade);
    let flat_shade = shades[0]
        .wrapping_mul(2)
        .wrapping_add(shades[1])
        .wrapping_add(shades[2])
        >> 2;
    let mut out_color = color;
    let mut out_texture = texture;
    let mut out_shades = Some(shades);
    let mut flat_filter_row = None;

    // Mid-size triangles clear the oracle filler's gouraud-interpolation bit
    // whether or not they are textured: the weighted corner-light value
    // `(2*a+b+c)>>2` becomes one flat shade. Textured ordinary-palette
    // triangles additionally sample the weighted-center texel `(2*v0+v1+v2)/4`
    // and the exact vertex-1 texel, mix those palette indices through the
    // DAT_00417a00 palette-pair table, and reduce the triangle to that one
    // flat color. A mixed color of zero suppresses the triangle. Hi-color
    // 0x80 textures are filter-row images rather than palette color images:
    // they use only the weighted-center byte as a flat filter row, skip the
    // palette-pair/zero-key reduction, and remain non-depth-writing filters.
    if oracle_area > 127 && oracle_area < OBJECT_MIP_FLAT_THRESHOLD {
        out_shades = Some([flat_shade, flat_shade, flat_shade]);
        if face_flags & 8 != 0 {
            if let Some((pixels, tex_width, tex_height, _key)) = texture {
                let tex_width_log2 = tex_width.trailing_zeros();
                let tex_height_log2 = tex_height.trailing_zeros();
                let weighted_u = (vertices[0].uv.0 as i32)
                    .wrapping_mul(2)
                    .wrapping_add(vertices[1].uv.0 as i32)
                    .wrapping_add(vertices[2].uv.0 as i32);
                let weighted_v = (vertices[0].uv.1 as i32)
                    .wrapping_mul(2)
                    .wrapping_add(vertices[1].uv.1 as i32)
                    .wrapping_add(vertices[2].uv.1 as i32);
                let center_texel_index = oracle_texture_index(
                    weighted_u as i64,
                    weighted_v as i64,
                    tex_width_log2,
                    tex_height_log2,
                    true,
                );
                let probe_texel_index = oracle_texture_index(
                    vertices[1].uv.0,
                    vertices[1].uv.1,
                    tex_width_log2,
                    tex_height_log2,
                    false,
                );
                let center_texel = pixels.get(center_texel_index).copied().unwrap_or(0);
                if face_flags & (1 << 7) != 0 {
                    flat_filter_row = Some(center_texel);
                } else {
                    let probe_texel = pixels.get(probe_texel_index).copied().unwrap_or(0);
                    out_color = center_texel;
                    if let Some(pair_blend) =
                        frame.blend_table.as_ref().filter(|table| table.len() >= 1 << 16)
                    {
                        out_color = pair_blend
                            [((center_texel as usize) << 8) | probe_texel as usize];
                    }
                    if out_color == 0 {
                        return;
                    }
                    out_texture = None;
                }
            }
        }
    }

    let key = subdivided_depth_key(vertices, face_flags, depth_scale);
    let point_key = subdivided_point_depth_key(vertices, depth_scale);
    fill_triangle_impl(
        frame,
        [vertices[0].screen.0, vertices[1].screen.0, vertices[2].screen.0],
        [vertices[0].screen.1, vertices[1].screen.1, vertices[2].screen.1],
        [vertices[0].screen.2, vertices[1].screen.2, vertices[2].screen.2],
        [vertices[0].uv, vertices[1].uv, vertices[2].uv],
        out_color,
        out_texture,
        key,
        face_flags,
        fog,
        out_shades,
        Some(oracle_area),
        Some(point_key),
        flat_filter_row,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn emit_oracle_node(
    frame: &mut Frame,
    camera: &PolyCamera,
    vertices: &[OracleTriVertex; 3],
    depth: u32,
    initial: bool,
    color: u8,
    texture: Option<(&[u8], usize, usize, u8)>,
    face_flags: u16,
    fog: Option<(&[u8], u8)>,
    initial_area_override: Option<u32>,
) {
    let computed_area = if initial { oracle_initial_area(vertices) } else { oracle_recursive_area(vertices) };
    let oracle_area = if initial { initial_area_override.unwrap_or(computed_area) } else { computed_area };
    let depth_permits = initial || depth <= OBJECT_SUBDIVISION_DEPTH_CAP;
    if OBJECT_AREA_SUBDIVIDE_THRESHOLD < oracle_area && face_flags & 8 != 0 && depth_permits {
        let camera_z = vertices.map(|v| v.cam.2 as i32 as u32);
        let mut min_vertex = 0usize;
        let mut max_vertex = 0usize;
        let mut min_depth = camera_z[0];
        let mut max_depth = camera_z[0];
        // The oracle's min/max walk uses unsigned <= in both directions, so
        // exact ties replace both endpoints with the later vertex.
        if camera_z[1] <= camera_z[0] {
            min_vertex = 1;
            min_depth = camera_z[1];
        }
        if camera_z[0] <= camera_z[1] {
            max_vertex = 1;
            max_depth = camera_z[1];
        }
        if camera_z[2] <= min_depth {
            min_vertex = 2;
            min_depth = camera_z[2];
        }
        if max_depth <= camera_z[2] {
            max_vertex = 2;
            max_depth = camera_z[2];
        }
        if min_vertex != max_vertex
            && min_depth <= x86_shl32(max_depth.wrapping_sub(min_depth), OBJECT_SUBDIVISION_DEPTH_SHIFT)
        {
            let near_vertex = vertices[min_vertex];
            let far_vertex = vertices[max_vertex];
            let midpoint_cam = (
                midpoint_i32(near_vertex.cam.0, far_vertex.cam.0),
                midpoint_i32(near_vertex.cam.1, far_vertex.cam.1),
                midpoint_i32(near_vertex.cam.2, far_vertex.cam.2),
            );
            let midpoint = OracleTriVertex {
                cam: midpoint_cam,
                screen: oracle_project_camera_point(camera, midpoint_cam),
                uv: (
                    midpoint_i32(near_vertex.uv.0, far_vertex.uv.0),
                    midpoint_i32(near_vertex.uv.1, far_vertex.uv.1),
                ),
                shade: ((near_vertex.shade as i32).wrapping_add(far_vertex.shade as i32) >> 1)
                    as u32,
            };
            let child_depth = if initial { 1 } else { depth + 1 };
            let mut first_child = *vertices;
            first_child[min_vertex] = midpoint;
            record_poly_stats(|stats| stats.subdivision_splits += 1);
            emit_oracle_node(
                frame, camera, &first_child, child_depth, false, color, texture,
                face_flags, fog, None,
            );
            let mut second_child = *vertices;
            second_child[max_vertex] = midpoint;
            emit_oracle_node(
                frame, camera, &second_child, child_depth, false, color, texture,
                face_flags, fog, None,
            );
            return;
        }
    }
    record_poly_stats(|stats| stats.leaves_emitted += 1);
    emit_oracle_leaf(frame, vertices, oracle_area, color, texture, face_flags, camera.depth_scale, fog);
}
