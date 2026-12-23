use super::projection::{x86_shl32, x86_shr32};

/// Texture index extraction used by the emitter's mip/flat reduction. UVs
/// are normalized 16.16 values; both the weighted-center probe and the exact
/// vertex-1 transparency probe use wrapping 32-bit x86 shift arithmetic.
/// Shared with the GPU scene extractor, which mirrors the same oracle probe.
pub fn oracle_texture_index(u: i64, v: i64, tex_wlog2: u32, tex_hlog2: u32, weighted: bool) -> usize {
    let (u_weighted, v_weighted) = if weighted {
        ((u as i32).wrapping_mul(1 << 14) as u32, (v as i32).wrapping_mul(1 << 14) as u32)
    } else {
        ((u as i32 as u32) << 16, (v as i32 as u32) << 16)
    };
    let texel_x = x86_shr32(u_weighted, 32u32.wrapping_sub(tex_wlog2));
    let texel_y = x86_shr32(v_weighted, 32u32.wrapping_sub(tex_hlog2));
    (x86_shl32(texel_y, tex_wlog2) | texel_x) as usize
}

#[inline]
pub(super) fn affine_texture_axis(quotient: i128, tex_dim: usize) -> usize {
    let scaled = (quotient * tex_dim as i128) >> 16;
    let dim = tex_dim as i128;
    if tex_dim.is_power_of_two() {
        // Euclidean remainder by a positive power of two is exactly the low
        // two's-complement bits, including for negative scaled coordinates.
        (scaled & (dim - 1)) as usize
    } else {
        scaled.rem_euclid(dim) as usize
    }
}
