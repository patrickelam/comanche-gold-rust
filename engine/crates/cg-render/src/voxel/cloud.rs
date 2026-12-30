use super::parallel::parallel_independent;
use super::sky::{
    lateral_from_screen_u_q16, oracle_roll_raster, oracle_sky_row_step_precision,
    planar_ray_from_lateral_trig,
};
use super::{cos32, sin32, Camera, Frame, POS_FRAC, RenderParams};
use crate::sky::{cloud_mip_from_scanline_quotient, CloudLayer, CLOUD_TRANSPARENT};

#[inline]
fn oracle_hi32(first: i32, second: i32) -> i32 {
    ((first as i64 * second as i64) >> 32) as i32
}

/// Byte-decoded `DAT_0042993e` cloud Bresenham shear-error quantum.
/// This is related to, but not interchangeable with, the terrain hybrid
/// quantum `DAT_004298b2`: it passes through AY, rollsec, and the oracle
/// 0xb505 mode constant before the scanline clipper consumes it.
pub(crate) fn oracle_cloud_shear_error(
    screen_width: i64,
    screen_height: i64,
    projection: &crate::camera::OracleProjection,
) -> i32 {
    if projection.roll_cos31 <= 0 || projection.roll_sin31 == 0 {
        return 0;
    }
    let rollsec = ((((32768i64) << 32) + ((projection.roll_cos31 as i64) >> 1))
        / projection.roll_cos31 as i64) as i32;
    let tan24 = ((projection.roll_sin31 as i64 * rollsec as i64) >> 23) as i32;
    let ay = crate::camera::aspect_y(screen_width, screen_height);
    let t1 = ((tan24 as i64 * ay as i64) >> 12) as i32;
    let t2 = ((t1 as i64 * rollsec as i64) >> 16) as i32;
    ((t2 as i64 * 46341i64) >> 16) as i32
}

/// Sample the oracle cloud mip lattice. The inner loop keeps x/z as
/// `position*4` in dwords, extracts the high `width_log2-mip` bits of each,
/// and interleaves them as `z<<(bits) | x` (the oracle's row-major
/// `shld eax,ebx,bits` construction). Power-of-two wraparound is implicit in
/// the discarded high bits.
#[inline]
fn oracle_cloud_texel(
    clouds: &CloudLayer,
    x_times_four: u32,
    z_times_four: u32,
    mip: usize,
) -> u8 {
    let width_bits = clouds.size.trailing_zeros() as usize;
    let level_bits = width_bits.saturating_sub(mip).min(31);
    let shift = 32usize - level_bits;
    let x_index = if shift >= 32 { 0 } else { x_times_four >> shift };
    let z_index = if shift >= 32 { 0 } else { z_times_four >> shift };
    let index = z_index.wrapping_shl(level_bits as u32) | x_index;
    let level = &clouds.mips[mip.min(clouds.mips.len() - 1)];
    if (index as usize) < level.len() {
        level[index as usize]
    } else {
        let level_side = (clouds.size >> mip).max(1);
        let wrapped_x = (x_index as usize) & (level_side - 1);
        let wrapped_z = (z_index as usize) & (level_side - 1);
        level[(wrapped_z * level_side + wrapped_x) % level.len().max(1)]
    }
}

/// Oracle scanline cloud-plane compositor (`FUN_0042cde1`) for the
/// below-plane case. Unlike a pinhole-cloud approximation, this renderer
/// seeds one scanline planar intersection from the sky vertical accumulator,
/// walks horizontal world positions by the width/roll q chain, and advances
/// the framebuffer cursor with the cloud Bresenham shear error. The output
/// write granularity (two or four replicated pixels) is part of the image.
///
/// The above-plane oracle branch is a separate mode-2-only loop; this
/// implementation retains a compact analytic fallback there because normal
/// cockpit evidence is below the cloud plane.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_cloud_plane_oracle(
    frame: &mut Frame,
    clouds: &CloudLayer,
    camera: &Camera,
    params: &RenderParams,
    projection: &crate::camera::OracleProjection,
    terrain_pitch_ca: i64,
    parallel: bool,
) {
    let width = frame.width as i64;
    let height = frame.height as i64;
    let projection_width = if params.projection_width > 0 {
        params.projection_width
    } else {
        width
    };
    let projection_height = if params.projection_height > 0 {
        params.projection_height
    } else {
        height
    };
    if width <= 0 || height <= 0 || clouds.altitude == 0 || clouds.mips.is_empty() {
        return;
    }
    let viewport_x = if params.viewport_width == 0 { 0 } else { params.viewport_x };
    let viewport_y = if params.viewport_height == 0 { 0 } else { params.viewport_y };
    let viewport_width = if params.viewport_width == 0 { width } else { params.viewport_width };
    let viewport_height = if params.viewport_height == 0 { height } else { params.viewport_height };
    if viewport_width <= 0 || viewport_height <= 0 {
        return;
    }

    let camera_alt_shifted = (camera.alt as i32).wrapping_shl(3);
    let cloud_alt_shifted = clouds.altitude.wrapping_shl(3);
    let delta_z_shifted = cloud_alt_shifted.wrapping_sub(camera_alt_shifted);
    if delta_z_shifted == 0 {
        return;
    }
    let below_plane = camera_alt_shifted <= cloud_alt_shifted;

    if !below_plane {
        // Compact compatibility fallback for the above-plane branch. It is
        // intentionally the old analytic row intersection rather than the
        // below-plane scanline seed chain; the byte-exact above-plane loop is
        // a separate oracle path.
        let group_width = if clouds.detail_mode == 4 { 4i64 } else { 2i64 };
        let read_offset = group_width / 2;
        let (sin_yaw, cos_yaw) = (sin32(camera.angle), cos32(camera.angle));
        let tangent_quantum = projection.q as i64;
        for row in viewport_y.max(0)..(viewport_y + viewport_height).min(height) {
            let rise = camera.horizon as i64 - row;
            if rise.signum() != (clouds.altitude as i64 - camera.alt).signum() || rise == 0 {
                continue;
            }
            let altitude_delta = (clouds.altitude as i64 - camera.alt).abs();
            let dist_world = (altitude_delta as i128 * projection.forward_step as i128
                / (rise.abs() as i128 * projection.s as i128)) as i64;
            let planar_adv = dist_world >> 3;
            if planar_adv < (1 << POS_FRAC) {
                continue;
            }
            let mip = cloud_mip_from_scanline_quotient(planar_adv.max(0) as u64, clouds.size)
                .min(clouds.mips.len() - 1);
            let mut column = viewport_x.max(0);
            while column < (viewport_x + viewport_width).min(width) {
                let screen_u_q16 = (column - width / 2) << 16;
                let lateral_q16 =
                    lateral_from_screen_u_q16(screen_u_q16, viewport_width, tangent_quantum);
                let (dir_x, dir_z) = planar_ray_from_lateral_trig(sin_yaw, cos_yaw, lateral_q16);
                let world_x = (camera.x >> 3) + (dir_x.wrapping_mul(planar_adv) >> 30);
                let world_z = (camera.z >> 3) + (dir_z.wrapping_mul(planar_adv) >> 30);
                let cloud_x = (world_x >> POS_FRAC) as i32 >> mip;
                let cloud_z = (world_z >> POS_FRAC) as i32 >> mip;
                let texel = clouds.sample(cloud_x, cloud_z, mip);
                let read_column = (column + read_offset).min(width - 1);
                let read_index = (row * width + read_column) as usize;
                let existing = frame.pixels[read_index];
                let blended = clouds
                    .shade_table
                    .get((texel as usize) << 8 | existing as usize)
                    .copied()
                    .unwrap_or(existing);
                let end = (column + group_width).min(width);
                for write_column in column..end {
                    let write_index = (row * width + write_column) as usize;
                    if write_index < frame.pixels.len() {
                        frame.pixels[write_index] = blended;
                    }
                }
                column += group_width;
            }
        }
        return;
    }

    let pair_mode = clouds.detail_mode == 2;
    let group_width = if pair_mode { 2i32 } else { 4i32 };
    let read_offset = group_width / 2;
    let q_multiplier = if pair_mode { 4i32 } else { 8i32 };
    let viewport_width_shift = if pair_mode { 1u32 } else { 2u32 };
    let seed_width_shift = if pair_mode { 2u32 } else { 3u32 };
    let shear_product_shift = if pair_mode { 4u32 } else { 5u32 };
    let bresenham_shift = if pair_mode { 5u32 } else { 6u32 };
    let mip_extra_shift = if pair_mode { 4u32 } else { 3u32 };

    let row_pitch = width as i32;
    let bottom_limit = ((viewport_y + viewport_height) as i32).wrapping_mul(row_pitch);
    let top_limit = (viewport_y as i32).wrapping_mul(row_pitch);
    let mut row_cursor = bottom_limit.wrapping_add(viewport_x as i32);

    let shear_error = oracle_cloud_shear_error(projection_width, projection_height, projection);
    let roll_raster = oracle_roll_raster(
        projection_width,
        projection_height,
        viewport_width,
        viewport_height,
        projection,
    );
    let cb94 = ((viewport_width as u32) >> viewport_width_shift) as i32;
    let shear_product =
        (cb94.wrapping_shl(shear_product_shift) as i64) * shear_error as i64;
    let mut shear_rows = ((shear_product * 2) >> 32) as i32;
    let row_shift_bytes = row_pitch.wrapping_mul(shear_rows);
    let mut leading_shear_rows = 0i32;
    if shear_rows < 0 {
        shear_rows = shear_rows.wrapping_neg();
        row_cursor = row_cursor.wrapping_sub(row_shift_bytes);
        leading_shear_rows = shear_rows;
    }
    let scan_count = shear_rows.wrapping_add(viewport_height as i32).wrapping_add(2);
    if scan_count <= 0 {
        return;
    }
    let trailing_rows_initial = (viewport_height as i32).wrapping_add(leading_shear_rows);
    let leading_rows_initial = leading_shear_rows;
    let row_cursor_initial = row_cursor;

    let sky_step = oracle_sky_row_step_precision(
        projection_width,
        projection_height,
        projection_width,
        params.fov_num,
        params.fov_den,
        camera.roll,
        params.enhanced_projection_precision,
    ) as i32;
    let vertical_seed_count =
        shear_rows.wrapping_add(viewport_height as i32).wrapping_add(10);
    let vertical_seed_factor = vertical_seed_count.wrapping_mul(1 << 16);
    let negative_step = sky_step.wrapping_mul(-32768);
    let mut ray_height_initial =
        ((vertical_seed_factor as i64 * negative_step as i64) >> 32) as i32;
    ray_height_initial = ray_height_initial.wrapping_add(
        (projection.s as i32)
            .wrapping_mul(3)
            .wrapping_add(terrain_pitch_ca as i32),
    );

    // Cloud Bresenham constants. The oracle keeps the low product word in
    // DAT_0042cb98, negating that word (not the whole product) on the
    // positive-shear branch.
    let mut bresenham_frac = shear_product as u32;
    let shear_sign_product = shear_error.wrapping_mul(group_width);
    let (error_step, horizontal_step, vertical_carry_step) =
        if shear_sign_product < 0 {
            let error_multiplier = if pair_mode { -2i32 } else { -4i32 };
            let row_term =
                ((shear_error.wrapping_mul(error_multiplier) >> 28)).wrapping_mul(row_pitch);
            (
                shear_error.wrapping_mul(if pair_mode { -32 } else { -64 }) as u32,
                group_width.wrapping_sub(row_term),
                -row_pitch,
            )
        } else {
            bresenham_frac = bresenham_frac.wrapping_neg();
            let mask_shift = if pair_mode { 27u32 } else { 26u32 };
            let mask = if pair_mode { i32::MAX as u32 } else { (1 << 30) - 1 };
            let row_term =
                ((((shear_error as u32) & mask) >> mask_shift) as i32).wrapping_mul(row_pitch);
            (
                shear_error.wrapping_shl(bresenham_shift) as u32,
                row_term.wrapping_add(group_width),
                row_pitch,
            )
        };

    // Skip-division reciprocal DAT_00429942.
    let skip_reciprocal = if shear_error > 512 || shear_error < -512 {
        ((1i64 << 36) / -(shear_error as i64)) as i32
    } else {
        0
    };

    let (sin_yaw, cos_yaw) = crate::camera::trig31(camera.angle);
    let double_forward_step = projection.forward_step.wrapping_mul(2);
    let forward_x_full = oracle_hi32(double_forward_step, sin_yaw.wrapping_neg());
    let forward_x = (forward_x_full >> 1).wrapping_mul(2);
    let forward_z = oracle_hi32(double_forward_step, cos_yaw.wrapping_neg());

    let scale_numerator =
        ((projection.q.wrapping_mul(q_multiplier)) as u32 as u64) << 32;
    let scale_denominator = projection.roll_cos31.max(1) as u32 as u64;
    let horizontal_scale = (scale_numerator / scale_denominator) as u32 as i32;
    let horizontal_x_step = oracle_hi32(horizontal_scale, cos_yaw);
    let horizontal_z_step = -oracle_hi32(horizontal_scale, sin_yaw);

    let scanline_shear_slope = ((roll_raster.b2 as i64) << 10) / viewport_height;
    let vertical_x_step = -oracle_hi32(scanline_shear_slope as i32, cos_yaw);
    let vertical_z_step = oracle_hi32(scanline_shear_slope as i32, sin_yaw);

    let width_seed_units = ((viewport_width as u32) >> seed_width_shift) as i32;
    let scan_center = scan_count.wrapping_neg() >> 1;
    let seed_x_base = forward_x
        .wrapping_sub(horizontal_x_step.wrapping_mul(width_seed_units))
        .wrapping_add(vertical_x_step.wrapping_mul(scan_center));
    let seed_z_base = forward_z
        .wrapping_sub(horizontal_z_step.wrapping_mul(width_seed_units))
        .wrapping_add(vertical_z_step.wrapping_mul(scan_center));

    let camera_x_shifted = (camera.x as i32).wrapping_shl(3);
    let camera_z_shifted = (camera.z as i32).wrapping_shl(3);
    let width_bits = clouds.size.trailing_zeros();
    let mip_shift = width_bits.wrapping_add(mip_extra_shift);
    let pixel_count = frame.pixels.len() as i32;

    // Scanline independence: the per-scanline seeds are affine recurrences
    // (closed-form in the scanline index), and with zero shear the Bresenham
    // error never carries - every scanline's writes stay inside its own
    // framebuffer row, so rows are written disjointly and the blend reads
    // cannot observe another scanline's output. The parallel partition can
    // therefore not change a single byte. Nonzero shear keeps the serial
    // scanline order: carry steps then move writes vertically across rows.
    let exact_rows = shear_error == 0;
    let pixels_base = frame.pixels.as_mut_ptr() as usize;
    let render_scanline = |scanline: i32| {
        let seed_x = seed_x_base.wrapping_add(vertical_x_step.wrapping_mul(scanline));
        let seed_z = seed_z_base.wrapping_add(vertical_z_step.wrapping_mul(scanline));
        let ray_height = ray_height_initial.wrapping_add(sky_step.wrapping_mul(scanline));
        let leading_rows = leading_rows_initial.wrapping_sub(scanline);
        let trailing_rows = trailing_rows_initial.wrapping_sub(scanline);
        let row_cursor = row_cursor_initial.wrapping_sub(row_pitch.wrapping_mul(scanline));
        if ray_height > 0 {
            let planar_steps = delta_z_shifted / ray_height;
            if planar_steps >= 0 {
                let mip = (((planar_steps as u32) >> mip_shift).min(8) as usize)
                    .min(clouds.mips.len() - 1);
                let mut position_x = seed_x
                    .wrapping_mul(planar_steps)
                    .wrapping_add(camera_x_shifted)
                    .wrapping_add(params.cloud_scroll_x);
                let mut position_z = seed_z
                    .wrapping_mul(planar_steps)
                    .wrapping_add(camera_z_shifted)
                    .wrapping_add(params.cloud_scroll_z);
                let step_x = horizontal_x_step.wrapping_mul(planar_steps);
                let step_z = horizontal_z_step.wrapping_mul(planar_steps);
                let mut group_count = if pair_mode {
                    ((viewport_width + 1) >> 1) as i32
                } else {
                    ((viewport_width + 2) >> 2) as i32
                };
                let mut cursor = row_cursor;
                let mut row_frac = bresenham_frac;

                // Byte-decoded shear clipping: skip whole groups whose
                // diagonal scanline starts outside the viewport. The unusual
                // OR constructions are the oracle's packed fixed-point
                // division operands, not independent integer terms.
                if leading_rows > 0 && skip_reciprocal != 0 {
                    let frac_is_nonzero = u32::from(row_frac != 0);
                    let (frac_shift, count_shift) =
                        if pair_mode { (13u32, 19u32) } else { (14u32, 18u32) };
                    let operand_low = row_frac.wrapping_neg() >> frac_shift;
                    let skip_count = leading_rows
                        .wrapping_add(1)
                        .wrapping_sub(frac_is_nonzero as i32)
                        .wrapping_shl(count_shift);
                    let division_operand = operand_low | skip_count as u32;
                    let skip = (((division_operand as i32 as i64)
                        * skip_reciprocal as i64)
                        >> 32) as i32 as u32;
                    if skip != 0 {
                        position_x = position_x.wrapping_add(step_x.wrapping_mul(skip as i32));
                        position_z = position_z.wrapping_add(step_z.wrapping_mul(skip as i32));
                        let carry_sum =
                            (error_step as u64) * skip as u64 + row_frac as u64;
                        row_frac = carry_sum as u32;
                        cursor = cursor
                            .wrapping_add(horizontal_step.wrapping_mul(skip as i32))
                            .wrapping_add(
                                ((carry_sum >> 32) as i32).wrapping_mul(vertical_carry_step),
                            );
                        group_count = group_count.wrapping_sub(skip as i32);
                    }
                }
                if group_count > 0 && trailing_rows < 0 && skip_reciprocal != 0 {
                    let (frac_shift, count_shift) =
                        if pair_mode { (13u32, 19u32) } else { (14u32, 18u32) };
                    let operand_low = row_frac >> frac_shift;
                    let skip_count = trailing_rows.wrapping_shl(count_shift);
                    let division_operand = operand_low | skip_count as u32;
                    let skip = (((division_operand as i32 as i64)
                        * skip_reciprocal as i64)
                        >> 32) as i32 as u32;
                    if skip != 0 {
                        position_x = position_x.wrapping_add(step_x.wrapping_mul(skip as i32));
                        position_z = position_z.wrapping_add(step_z.wrapping_mul(skip as i32));
                        let carry_sum =
                            (error_step as u64) * skip as u64 + row_frac as u64;
                        row_frac = carry_sum as u32;
                        cursor = cursor
                            .wrapping_add(horizontal_step.wrapping_mul(skip as i32))
                            .wrapping_add(
                                ((carry_sum >> 32) as i32).wrapping_mul(vertical_carry_step),
                            );
                        group_count = group_count.wrapping_sub(skip as i32);
                    }
                }

                if group_count > 0 {
                    let mut texel_x_times4 = position_x.wrapping_mul(4) as u32;
                    let mut texel_z_times4 = position_z.wrapping_mul(4) as u32;
                    let step_x_times4 = step_x.wrapping_mul(4) as u32;
                    let step_z_times4 = step_z.wrapping_mul(4) as u32;
                    for _group in 0..group_count {
                        if cursor < bottom_limit && cursor >= top_limit {
                            let texel = oracle_cloud_texel(clouds, texel_x_times4, texel_z_times4, mip);
                            if texel != CLOUD_TRANSPARENT {
                                let read_index = cursor.wrapping_add(read_offset);
                                // SAFETY: scanlines write disjoint framebuffer
                                // rows (zero-shear parallel dispatch) or run
                                // in the oracle's serial scanline order; the
                                // index bounds test precedes every access.
                                let existing = if read_index >= 0 && read_index < pixel_count {
                                    unsafe { *(pixels_base as *const u8).add(read_index as usize) }
                                } else {
                                    0
                                };
                                let blended = clouds
                                    .shade_table
                                    .get(((texel as usize) << 8) | existing as usize)
                                    .copied()
                                    .unwrap_or(existing);
                                for group_byte in 0..group_width {
                                    let write_index = cursor.wrapping_add(group_byte);
                                    if write_index >= 0 && write_index < pixel_count {
                                        unsafe {
                                            *(pixels_base as *mut u8).add(write_index as usize) =
                                                blended;
                                        }
                                    }
                                }
                            }
                        }
                        cursor = cursor.wrapping_add(horizontal_step);
                        texel_x_times4 = texel_x_times4.wrapping_add(step_x_times4);
                        texel_z_times4 = texel_z_times4.wrapping_add(step_z_times4);
                        let (next_frac, carry) = row_frac.overflowing_add(error_step);
                        row_frac = next_frac;
                        if carry {
                            cursor = cursor.wrapping_add(vertical_carry_step);
                        }
                    }
                }
            }
        }
    };
    if exact_rows && parallel && scan_count > 1 {
        parallel_independent(scan_count as usize, true, |index| render_scanline(index as i32));
    } else {
        for scanline in 0..scan_count {
            render_scanline(scanline);
        }
    }
}
