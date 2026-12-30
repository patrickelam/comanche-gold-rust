use super::{cos32, sin32};

#[cfg(test)]
pub(crate) fn sky_row_step(width: i64, fov_num: u32, fov_den: u32) -> i64 {
    let half_fov_angle = crate::camera::zoom_scalar_from_fraction(fov_num, fov_den) >> 1;
    let (sin_half, cos_half) = crate::camera::trig31(half_fov_angle);
    let cos_half = (cos_half as i64).max(1);
    let tangent_q17 = ((sin_half as i64) << 17) / cos_half;
    (2 * (tangent_q17 / width.max(1))).max(1)
}

/// Magnitude of the oracle sky row accumulator step, `-DAT_0042cbd0`.
/// Byte chain: `t=(q*AX)>>14`, then `step=-high32(t*roll_cos)`. The
/// framebuffer dimensions determine mode aspect AX; the viewport width
/// determines the width-floored q quantum.
#[allow(dead_code)]
pub(crate) fn oracle_sky_row_step(
    screen_width: i64,
    screen_height: i64,
    viewport_width: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> i64 {
    oracle_sky_row_step_precision(
        screen_width,
        screen_height,
        viewport_width,
        fov_num,
        fov_den,
        roll,
        false,
    )
}

/// CPU Enhanced form of the sky row step. Only the width-divided tangent
/// quantum changes: it is rounded rather than floor-truncated. The rest of
/// the byte-decoded aspect/roll chain remains intact.
#[allow(clippy::too_many_arguments)]
pub(crate) fn oracle_sky_row_step_precision(
    screen_width: i64,
    screen_height: i64,
    viewport_width: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
    round_horizontal_tangent_quantum: bool,
) -> i64 {
    let half_fov_angle = crate::camera::zoom_scalar_from_fraction(fov_num, fov_den) >> 1;
    let (sin_half, cos_half) = crate::camera::trig31(half_fov_angle);
    let cos_half = (cos_half as i64).max(1);
    let tangent_q17 = ((sin_half as i64) << 17) / cos_half;
    let width = viewport_width.max(1);
    let tangent_quantum = if round_horizontal_tangent_quantum {
        (tangent_q17 + width / 2) / width
    } else {
        tangent_q17 / width
    };
    let aspect_x_q16 = crate::camera::aspect_x(screen_width, screen_height) as i64;
    let scaled_tangent = (tangent_quantum * aspect_x_q16) >> 14;
    let (_, roll_cos) = crate::camera::clamped_roll_trig31(roll);
    ((scaled_tangent * roll_cos.max(1) as i64) >> 32).max(1)
}

/// Oracle sky accumulator seed at the first scanline. `step_magnitude` is
/// positive (`-DAT_0042cbd0`); the scanline loop subtracts it. The first
/// product is the byte-decoded high32 recurrence term, not a floating-point
/// geometry approximation.
pub(crate) fn oracle_sky_seed(
    camera_centered_ray: i64,
    scanline_count: i64,
    step_magnitude: i64,
) -> i64 {
    // camera_centered_ray is the byte-decoded DAT_0042988e for the world-view
    // pass. With DAT_00429932 == 0 the chain reduces to DAT_004298ca +
    // 3*DAT_0042989a; the caller supplies that value.
    let count_q16 = (scanline_count as i32).wrapping_shl(16) as i64;
    let step_q15 = (step_magnitude as i32).wrapping_shl(15) as i64;
    ((count_q16 * step_q15) >> 32) + camera_centered_ray + 4 * step_magnitude
}

/// Byte-decoded leading shear row count and total scanline count for
/// `voxel_sky_depth_clear`. The oracle multiplies `(width*8)` by the cloud
/// shear coefficient DAT_0042993e, doubles the packed high word with carry,
/// and uses the absolute row count in the vertical seed recurrence. Positive
/// shear also introduces leading clipped rows before the viewport body.
pub(crate) fn oracle_sky_scanline_geometry(viewport_width: i64, viewport_height: i64, shear_error: i32) -> (i64, i64) {
    let shear_product = (viewport_width.max(0) * 8) * shear_error as i64;
    // The oracle's `add eax,eax` / `adc edx,edx` pair doubles the packed
    // high dword WITH the low-dword carry, and `adc` keeps the result in a
    // 32-bit register: for a negative shear product the high dword is
    // 0xFFFFFFFF.. and the doubled value wraps to a small NEGATIVE signed
    // row count, not a huge positive one. Extending the raw high word to
    // i64 before doubling (the former behavior) turned every negatively
    // sheared frame into ~2^33 phantom leading rows, so the sky walk's
    // write cursor started trillions of bytes below the clip window and no
    // sky scanline was ever emitted - stale terrain persisted as smear.
    // Reproduce the 32-bit wrap, then sign-extend for the signed compares.
    let product_low = shear_product as u32;
    let product_high = (shear_product >> 32) as u32;
    let doubled_high = product_high
        .wrapping_mul(2)
        .wrapping_add(u32::from(product_low.checked_add(product_low).is_none())) as i32 as i64;
    let leading_rows = if doubled_high > 0 { doubled_high } else { 0 };
    let scanline_count = doubled_high.abs() + viewport_height + 1;
    (scanline_count, leading_rows)
}

/// Byte-decoded `voxel_sky_depth_clear` (0042de7d) pixel pass. Each
/// accumulator iteration writes one sheared scanline as `(width+3)/4` packed
/// 4-pixel groups; the write cursor advances `group_step` byte offsets per
/// group while a shared 32-bit error word accumulates `err_inc` once per
/// column. A carry of that word bumps the cursor by `carry_step` (one pitch
/// row up or down depending on shear sign) and writes the SAME column again
/// on the bumped row; that carry write consumes neither an err increment
/// nor a group slot, so every scanline still covers the full group range.
/// The oracle writes a mirrored
/// 0xffffffff depth pair in the same walk; cg-render's fill of the whole
/// depth buffer to u32::MAX immediately after this pass has the same sky
/// semantics in the wider lane, so only the pixel bytes are emitted here.
///
/// The clip window is the linear byte-offset range
/// `[viewport_y*pitch, (viewport_y+viewport_height)*pitch)`: out-of-window
/// groups are scanned forward until the first in-window group (the "leading
/// shear row" reciprocal fast-forward only moves that scan position), and
/// the write loop stops as soon as the cursor leaves the window again.
#[allow(clippy::too_many_arguments)]
pub(crate) fn voxel_sky_depth_clear(
    pixels: &mut [u8],
    pitch: i64,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
    shear_error: i32,
    scanline_count: i64,
    leading_rows: i64,
    mut accumulator: i64,
    row_step: i64,
    ordered_pair: impl Fn(i64) -> (u8, u8),
) {
    let total_groups = (viewport_width + 3) >> 2;
    let clip_lo = viewport_y * pitch;
    let clip_hi = (viewport_y + viewport_height) * pitch;
    // Shear-coefficient decomposition (0042de7d): product = width*8*shear.
    // The low 32 bits initialize the per-iteration error word; the doubled
    // high word is the row shear that becomes `leading_rows`.
    let shear_product = (viewport_width.max(0) * 8) * shear_error as i64;
    let shear_product_low = shear_product as u32;
    let (error_init, error_inc, group_step, carry_step): (u32, u32, i64, i64) =
        if shear_error.wrapping_mul(4) < 0 {
            (
                shear_product_low,
                shear_error.wrapping_mul(-64) as u32,
                -i64::from(shear_error.wrapping_mul(-4) >> 28) * pitch + 4,
                -pitch,
            )
        } else {
            (
                shear_product_low.wrapping_neg(),
                (shear_error << 6) as u32,
                i64::from((shear_error & ((1 << 30) - 1)) >> 26) * pitch + 4,
                pitch,
            )
        };
    // DAT_00429942 = 2^36 / -shear: the reciprocal used to fast-forward the
    // cursor across leading rows that start above the clip window.
    let skip_reciprocal = if shear_error > 512 || shear_error < -512 {
        (1i64 << 36) / -(shear_error as i64)
    } else {
        0
    };
    // The write cursor for iteration zero starts `leading_rows + 1` pitch
    // rows above the clip window origin (iVar8 = cb90 + 299b8 - lead*P - P).
    let mut cursor_base = clip_lo + viewport_x - (leading_rows + 1) * pitch;
    let mut leading_rows_left = leading_rows;
    let mut trailing_rows_left = viewport_height + 1 + leading_rows;
    let mut scanlines_remaining = scanline_count;
    while accumulator >= 0 && scanlines_remaining > 0 {
        let mut groups_remaining = total_groups;
        let mut error_accumulator = error_init;
        let mut cursor = cursor_base;
        let mut should_scan = true;
        if leading_rows_left > 0 {
            // Reciprocal fast-forward across a leading shear row's clipped
            // prefix. The inner term mixes the error-word seed with the
            // remaining leading counter at bit 18, exactly as decoded.
            let skip_operand = -(((error_init.wrapping_neg() >> 14) as i32)
                | (((leading_rows_left + 1) - i64::from(error_init != 0)) << 18) as i32)
                as i64;
            // Oracle 64-bit imul keeps only the low product word; wrap like
            // the hardware instead of trapping on overflow.
            let skip = (skip_operand.wrapping_mul(skip_reciprocal) >> 32) as u32 as i64;
            let advanced = (error_inc as u64)
                .wrapping_mul(skip as u64)
                .wrapping_add(error_init as u64);
            error_accumulator = advanced as u32;
            cursor += group_step * skip + ((advanced >> 32) as i64) * carry_step;
            if skip <= groups_remaining {
                groups_remaining -= skip;
                should_scan = groups_remaining != 0;
            } else {
                should_scan = false;
            }
        }
        if should_scan {
            if trailing_rows_left < 0 {
                let skip_operand =
                    -(((error_accumulator >> 14) as i32) | ((trailing_rows_left as i32) << 18))
                        as i64;
                // Same wrapped 64-bit imul as the leading-row path above.
                let skip = (skip_operand.wrapping_mul(skip_reciprocal) >> 32) as u32 as i64;
                let advanced = (error_inc as u64)
                    .wrapping_mul(skip as u64)
                    .wrapping_add(error_accumulator as u64);
                error_accumulator = advanced as u32;
                cursor += group_step * skip + ((advanced >> 32) as i64) * carry_step;
                if skip <= groups_remaining {
                    groups_remaining -= skip;
                    should_scan = groups_remaining != 0;
                } else {
                    should_scan = false;
                }
            }
            if should_scan {
                // Scan forward to the first in-window group; every scanned
                // group advances the shared error word.
                while groups_remaining > 0 && !(cursor >= clip_lo && cursor < clip_hi) {
                    cursor += group_step;
                    let (next, carry) = error_accumulator.overflowing_add(error_inc);
                    error_accumulator = next;
                    if carry {
                        cursor += carry_step;
                    }
                    groups_remaining -= 1;
                }
                if groups_remaining > 0 && cursor >= clip_lo && cursor < clip_hi {
                    let (level_high, level_low) = ordered_pair(accumulator);
                    let (first, second) = if (scanlines_remaining & 1) != 0 {
                        (level_low, level_high)
                    } else {
                        (level_high, level_low)
                    };
                    let packed = u32::from_ne_bytes([first, first, second, second]);
                    let mut slots = groups_remaining;
                    // Write loop (0042e13b byte-decoded): window check, write
                    // the packed 4-byte group, then the cursor gains
                    // group_step, the error word gains err_inc, and a real
                    // carry of that add bumps the cursor by carry_step. The
                    // carry's branch target is the same window-check entry,
                    // so a carried iteration is an ordinary next group: it
                    // consumes one slot and lands group_step+carry_step from
                    // the previous write - there is no extra same-column
                    // rewrite.
                    loop {
                        if !(cursor >= clip_lo && cursor < clip_hi) {
                            break;
                        }
                        let at = cursor as usize;
                        if at + 4 <= pixels.len() {
                            pixels[at..at + 4].copy_from_slice(&packed.to_ne_bytes());
                        }
                        cursor += group_step;
                        let (next, carry) =
                            error_accumulator.overflowing_add(error_inc);
                        error_accumulator = next;
                        if carry {
                            cursor += carry_step;
                        }
                        slots -= 1;
                        if slots <= 0 {
                            break;
                        }
                    }
                }
            }
        }
        cursor_base += pitch;
        leading_rows_left -= 1;
        trailing_rows_left -= 1;
        accumulator -= row_step;
        scanlines_remaining -= 1;
    }
}

/// Horizontal tangent of the half-field-of-view in the oracle's q17 format.
#[cfg(test)]
pub(crate) fn half_fov_tan_q17(fov_num: u32, fov_den: u32) -> i64 {
    let half_fov_angle = crate::camera::zoom_scalar_from_fraction(fov_num, fov_den) >> 1;
    let (sin_half, cos_half) = crate::camera::trig31(half_fov_angle);
    let cos_half = (cos_half as i64).max(1);
    ((sin_half as i64) << 17) / cos_half
}

/// Planar pinhole ray direction for one screen column, in the same 2.30
/// vector format as `sin32/cos32`. The oracle object visibility pass
/// measures camera-forward depth as `-dz*cos(yaw) - dx*sin(yaw)`, so camera
/// forward is `(-sin yaw, -cos yaw)`; the byte-decoded horizontal ray steps
/// keep screen right as `(cos yaw, -sin yaw)`. The lateral coefficient is
/// tangent-linear, not angle-linear. This is the key object/terrain contact
/// invariant: at a planar camera depth `z`, lateral world displacement is
/// `z*xscreen/focal`, exactly the reciprocal of `polymgr_vertex_project`'s
/// pinhole x/z division.
pub(crate) fn planar_column_ray(
    column: i64,
    width: i64,
    yaw: u32,
    tangent_quantum: i64,
) -> (i64, i64) {
    // The oracle width-floored quantum q is tangent/2^16 per screen pixel.
    // Column W/2 is the exact projection center, so the q16 lateral tangent
    // is simply (column - W/2)*q; the factored form below avoids a fractional
    // center division at odd widths.
    let lateral_q16 = ((2 * column - width.max(1)) * tangent_quantum) / 2;
    planar_ray_from_lateral(yaw, lateral_q16)
}

/// Construct a planar pinhole ray direction from a tangent-linear lateral
/// coefficient in 16.16. This factored form is shared by the legacy
/// zero-roll integer-column path and the rolled direct-seed path, whose
/// lateral coordinate is a fractional inverse-projection result.
#[inline]
pub(crate) fn planar_ray_from_lateral(yaw: u32, lateral_q16: i64) -> (i64, i64) {
    planar_ray_from_lateral_trig(sin32(yaw), cos32(yaw), lateral_q16)
}

/// Pinhole ray construction with the frame-invariant yaw trig already
/// evaluated. Hoisting this is mathematically identical but avoids running
/// the 30-iteration CORDIC recurrence inside every rolled terrain sample.
#[inline]
pub(crate) fn planar_ray_from_lateral_trig(
    sin_yaw: i64,
    cos_yaw: i64,
    lateral_q16: i64,
) -> (i64, i64) {
    // Trig amplitude is 2.30 and the tangent coefficient is 16.16; the
    // product shift is therefore 16, leaving the sum in 2.30.
    let dir_x = -sin_yaw + ((cos_yaw * lateral_q16) >> 16);
    let dir_z = -cos_yaw - ((sin_yaw * lateral_q16) >> 16);
    (dir_x, dir_z)
}

/// Convert a canonical (pre-composite-roll) horizontal screen offset in
/// 16.16 pixels to the tangent-linear lateral ray coefficient in 16.16.
/// At the ideal 90° FOV the screen edge is tangent 1.0; non-default zoom
/// enters through `tan_half_q17`, exactly as in `planar_column_ray`.
#[inline]
pub(crate) fn lateral_from_screen_u_q16(
    screen_u_q16: i64,
    _width: i64,
    tangent_quantum: i64,
) -> i64 {
    // q is already a per-pixel tangent quantum in 16.16 units; no second
    // width division occurs in the oracle's inverse projection.
    (screen_u_q16 * tangent_quantum) >> 16
}

/// Inverse-map one final screen offset vector through the composite roll
/// matrix into canonical zero-roll screen coordinates. Inputs and outputs
/// are 16.16 pixel offsets from the viewport center; the matrix itself is
/// 2.30. This is seed construction, not framebuffer resampling: the result
/// selects the world ray that the pixel marches/samples directly.
#[inline]
pub(crate) fn inverse_roll_screen_uv(
    composite: &crate::poly::RollComposite,
    offset_x_q16: i64,
    offset_y_q16: i64,
) -> (i64, i64) {
    let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
    (
        ((inv_00 * offset_x_q16) + (inv_01 * offset_y_q16)) >> 30,
        ((inv_10 * offset_x_q16) + (inv_11 * offset_y_q16)) >> 30,
    )
}

/// Byte-decoded rolled-terrain screen/ray hybrid constants from
/// `camera_ray_setup`. Units intentionally remain the oracle's integer
/// units: `a2` is the per-column ray-height slope quantum (same scale as
/// `S`), `b2` is the post-`>>8` screen-hybrid shear quantum, and the `e*`
/// values are fixed-point clip limits rather than geometric floating-point
/// slopes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct OracleRollRaster {
    pub(crate) a2: i64,
    pub(crate) b2: i64,
    pub(crate) b6: i64,
    pub(crate) a6: i64,
    pub(crate) aa: i64,
    pub(crate) ae: i64,
    pub(crate) e2: i64,
    pub(crate) e6: i64,
    pub(crate) column_count: i64,
    pub(crate) horizontal_center_q16: i64,
}

/// Byte-exact rolled planar ray basis from `camera_ray_setup`:
/// forward x/z, then per-column lateral x/z. Inputs use the oracle's
/// amplitude-2^31 trig and unscaled forward step units.
#[inline]
pub(crate) fn oracle_roll_planar_basis(
    sin_yaw: i64,
    cos_yaw: i64,
    forward_step: i64,
    lateral_quantum: i64,
) -> (i64, i64, i64, i64) {
    (
        ((forward_step * 2) * -sin_yaw) >> 32,
        ((forward_step * 2) * -cos_yaw) >> 32,
        ((lateral_quantum * 2) * cos_yaw) >> 32,
        ((lateral_quantum * 2) * -sin_yaw) >> 32,
    )
}

const SQRT2_Q8_24: i64 = 23_726_566;
const SQRT2_Q3_16: i64 = 92_682;

pub(crate) fn oracle_roll_raster(
    screen_width: i64,
    screen_height: i64,
    viewport_width: i64,
    viewport_height: i64,
    projection: &crate::camera::OracleProjection,
) -> OracleRollRaster {
    // Chain at 0042c6a0..0042c6c3. `tan24` is roll tangent in 8.24 through
    // the oracle rollsec reciprocal; `q2` is q scaled by the shared V/2^16
    // factor. The two magic constants are sqrt(2) in 8.24 and 3.16.
    // Oracle rollsec in 16.16, reconstructed from the clamped trig already
    // present in the projection. Multiplying roll sine by that reciprocal
    // and shifting 23 is the byte-decoded 8.24 tangent quantum.
    let roll_secant = if projection.roll_cos31 > 0 {
        (((1i64 << 47) + ((projection.roll_cos31 as i64) >> 1))
            / projection.roll_cos31 as i64) as i32
    } else {
        0
    };
    let roll_tangent_8_24 = (projection.roll_sin31 as i64 * roll_secant as i64) >> 23;
    let scaled_q = (projection.q as i64 * projection.forward_step as i64) >> 16;
    let sqrt2_term = (roll_tangent_8_24 * SQRT2_Q8_24) >> 32;
    let ray_height_slope = ((sqrt2_term * scaled_q) + (1 << 16)) >> 17;

    // Chain at 0042c6c8..0042c6e8. Aspect-X is 16.16; after multiplication
    // by sqrt(2) in 3.16 and the final shift this is the oracle's raw
    // horizontal shear coefficient. The camera setup then mutates it by
    // `sar 8`; that post-shift value is the hybrid quantum consumed here.
    let aspect_x_q16 = crate::camera::aspect_x(screen_width, screen_height) as i64;
    let aspect_tangent_1 = (aspect_x_q16 * roll_tangent_8_24) >> 24;
    let aspect_tangent_2 = (aspect_tangent_1 * projection.roll_cos31 as i64) >> 31;
    let shear_raw = (aspect_tangent_2 * SQRT2_Q3_16) >> 16;
    let hybrid_shear = shear_raw >> 8;
    let row_limit = (screen_width << 8) - hybrid_shear;
    let shear_extent = -(viewport_height - 1) * hybrid_shear;
    let (clip_low, clip_high) =
        if shear_extent < 0 { (shear_extent, 0) } else { (0, shear_extent) };
    // Exact oracle sign folding at 0042c879..0042c893: xor with the sign
    // mask, then <<8 (the usual `-1` correction of abs is intentionally
    // absent), plus viewport width in 16.16.
    let sign_mask = shear_extent >> 63;
    let clip_extent_q8 = ((shear_extent ^ sign_mask) << 8) + (viewport_width << 16);
    let clip_extent = clip_extent_q8 >> 8;
    let column_count = ((clip_extent_q8 + (1 << 15)) >> 16) + 1;
    // DAT_0042992e is zero for the ordinary forward viewport. The oracle
    // center multiplier is `2*DAT_0042992e + e6 - 1`; half of that is the
    // column coordinate whose ray is the optical center.
    let horizontal_center_q16 = (clip_extent_q8 - 1) >> 1;
    OracleRollRaster {
        a2: ray_height_slope,
        b2: hybrid_shear,
        b6: row_limit,
        a6: shear_extent,
        aa: clip_low,
        ae: clip_high,
        e2: clip_extent,
        e6: clip_extent_q8,
        column_count,
        horizontal_center_q16,
    }
}
