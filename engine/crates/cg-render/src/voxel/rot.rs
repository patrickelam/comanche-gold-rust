use super::{cos32, sin32, Frame};

/// Rotate an overscanned source frame and crop it back to the requested
/// output size. The source must be large enough that inverse-mapped output
/// corners still land inside it; this is how roll avoids black triangular
/// borders without changing the columnar voxel projection.
pub fn rotate_crop_frame(source: &Frame, angle: u32, width: usize, height: usize) -> Frame {
    let mut out = Frame::new(width, height);
    let out_width = width as i64;
    let out_height = height as i64;
    let src_width = source.width as i64;
    let src_height = source.height as i64;
    let out_center_x = out_width / 2;
    let out_center_y = out_height / 2;
    let src_center_x = src_width / 2;
    let src_center_y = src_height / 2;
    let sin_angle = sin32(angle);
    let cos_angle = cos32(angle);
    for y in 0..out_height {
        for x in 0..out_width {
            let offset_x = x - out_center_x;
            let offset_y = y - out_center_y;
            let sample_x = src_center_x + ((offset_x * cos_angle + offset_y * sin_angle) >> 30);
            let sample_y =
                src_center_y + ((-offset_x * sin_angle + offset_y * cos_angle) >> 30);
            let dest_index = (y * out_width + x) as usize;
            if sample_x >= 0 && sample_x < src_width && sample_y >= 0 && sample_y < src_height {
                let src_index = (sample_y * src_width + sample_x) as usize;
                out.pixels[dest_index] = source.pixels[src_index];
                out.depth[dest_index] = source.depth[src_index];
            }
        }
    }
    out
}

/// Camera-roll compositor implementing the oracle's composite roll
/// transform - roll-dependent focal scaling composed with the projection
/// shear - as one affine inverse-mapping pass over the overscanned source
/// frame, cropped back to the requested output size. See
/// `poly::roll_composite_transform` for the byte evidence: the oracle
/// scales `KX ∝ sec(roll)` and `KY ∝ cos(roll)` in both the polygon
/// projection AND the terrain raycaster ray seeds, then shears. Without
/// the focal scaling the bare shear pair squeezes the image anamorphically
/// (`cos²` horizontal vs `1` vertical scale on the diagonal) - the visible
/// horizon squash in banked flight. The composite keeps both diagonal
/// terms at `cos(roll)`, uniform at all bank angles, and at 45° roll the
/// transform is exactly the rotation matrix.
///
/// Applying one affine transform to the finished world frame is
/// bit-coherent: every pixel samples through the same inverse map, so
/// terrain, objects, and ordnance can never drift or shear against each
/// other.
///
/// The transform pivot is the oracle projection center - the viewport
/// center, NOT the pitch-displaced horizon. Byte evidence (00425aa0,
/// render-pipeline.md): `screen_y8 = center_y8 + ybase` with
/// `center_y8 = Y0·256 + H·128` carrying no pitch term, so the shear field
/// is pitch-independent and the worst-case displacement is bounded by the
/// roll clamp alone. Zero roll reproduces the exact center crop.
pub fn shear_roll_frame(
    source: &Frame,
    composite: &crate::poly::RollComposite,
    width: usize,
    height: usize,
) -> Frame {
    let mut out = Frame::new(width, height);
    let out_width = width as i64;
    let out_height = height as i64;
    let src_width = source.width as i64;
    let src_height = source.height as i64;
    let out_center_x = out_width / 2;
    let out_center_y = out_height / 2;
    let src_center_x = src_width / 2;
    let src_center_y = src_height / 2;
    let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
    for y in 0..out_height {
        let offset_y = y - out_center_y;
        // Hoist the row-invariant inverse terms.
        let row_base_x = inv_01 * offset_y + (1i64 << 29);
        let row_base_y = inv_11 * offset_y + (1i64 << 29);
        for x in 0..out_width {
            let offset_x = x - out_center_x;
            let mapped_offset_x = (inv_00 * offset_x + row_base_x) >> 30;
            let mapped_offset_y = (inv_10 * offset_x + row_base_y) >> 30;
            let sample_x = src_center_x + mapped_offset_x;
            let sample_y = src_center_y + mapped_offset_y;
            if sample_x < 0 || sample_x >= src_width || sample_y < 0 || sample_y >= src_height {
                continue;
            }
            let src_index = (sample_y * src_width + sample_x) as usize;
            let dest_index = (y * out_width + x) as usize;
            out.pixels[dest_index] = source.pixels[src_index];
            out.depth[dest_index] = source.depth[src_index];
        }
    }
    out
}

/// Minimum overscanned source size for `shear_roll_frame` at the given
/// composite transform, such that every output pixel of an `out_w`×`out_h`
/// crop inverse-maps inside the source. This is the adaptive counterpart of
/// fixed worst-case margins: the displacement field depends only on the
/// roll angle (the pivot is pitch-independent - byte evidence in
/// render-pipeline.md), so the required margins scale with the CURRENT roll
/// magnitude, shrinking to the output size plus rounding slack at zero roll.
///
/// Exactness argument: the inverse map is LINEAR in the screen coordinates
/// (plus a uniform rounding bias), so its extreme positions over the output
/// rectangle are attained at the four corners. Evaluating the corners with
/// the same integer rounding as the compositor and adding two pixels of
/// slack for the asymmetric center truncation (`w/2` on even/odd sizes)
/// therefore guarantees coverage mathematically; the exhaustive inverse-map
/// scan test pins this empirically across the roll range.
pub fn roll_overscan_size(
    out_w: usize,
    out_h: usize,
    composite: &crate::poly::RollComposite,
) -> (usize, usize) {
    let half_width = (out_w / 2) as i64;
    let half_height = (out_h / 2) as i64;
    let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
    let mut max_sample_x = half_width;
    let mut max_sample_y = half_height;
    for &corner_offset_x in &[-half_width, half_width - 1] {
        for &corner_offset_y in &[-half_height, half_height - 1] {
            let mapped_offset_x =
                ((inv_00 * corner_offset_x + inv_01 * corner_offset_y) + (1i64 << 29)) >> 30;
            let mapped_offset_y =
                ((inv_10 * corner_offset_x + inv_11 * corner_offset_y) + (1i64 << 29)) >> 30;
            max_sample_x = max_sample_x.max(mapped_offset_x.abs());
            max_sample_y = max_sample_y.max(mapped_offset_y.abs());
        }
    }
    // Two pixels of slack cover the center truncation asymmetry and rounding
    // bias; quantize up to 32-pixel steps so smooth roll changes do not
    // flip-flop the frame shape every frame.
    let slack = 2;
    let quantize = |extent: i64| ((extent as usize) + 31) & !31;
    let width = quantize(2 * (max_sample_x + slack)).max(out_w);
    let height = quantize(2 * (max_sample_y + slack)).max(out_h);
    (width, height)
}

/// Geometry of an overscanned source frame for one output viewport and
/// arbitrary projection pivot. `origin_x/origin_y` are the output-frame
/// coordinates represented by source pixel `(0,0)`. Both axes are centered
/// exactly on the pivot: the scratch frame is not a newly centered camera
/// view, it is an enlarged canvas around the same pilot-eye ray fan. Keeping
/// quantization slack symmetric is important because the sky, cloud, terrain,
/// and object seed chains all derive their vertical phase from that center.
///
/// The returned rectangle covers the inverse-mapped corners of the clipped
/// output viewport with two pixels of slack. Since the compositor inverse
/// is affine, those corner extremes bound every interior sample.
#[allow(clippy::too_many_arguments)]
pub fn roll_overscan_viewport_geometry(
    output_width: usize,
    output_height: usize,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
    pivot_x: i64,
    pivot_y: i64,
    composite: &crate::poly::RollComposite,
) -> Option<(usize, usize, i64, i64)> {
    let frame_width = output_width as i64;
    let frame_height = output_height as i64;
    let left = viewport_x.max(0);
    let top = viewport_y.max(0);
    let right = (viewport_x + viewport_width).min(frame_width);
    let bottom = (viewport_y + viewport_height).min(frame_height);
    if left >= right || top >= bottom {
        return None;
    }
    let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
    let mut min_x = i64::MAX;
    let mut max_x = i64::MIN;
    let mut min_y = i64::MAX;
    let mut max_y = i64::MIN;
    for corner_x in [left, right - 1] {
        for corner_y in [top, bottom - 1] {
            let offset_x = corner_x - pivot_x;
            let offset_y = corner_y - pivot_y;
            let sample_x = pivot_x
                + ((inv_00 * offset_x + inv_01 * offset_y + (1i64 << 29)) >> 30);
            let sample_y = pivot_y
                + ((inv_10 * offset_x + inv_11 * offset_y + (1i64 << 29)) >> 30);
            min_x = min_x.min(sample_x);
            max_x = max_x.max(sample_x);
            min_y = min_y.min(sample_y);
            max_y = max_y.max(sample_y);
        }
    }
    min_x -= 2;
    max_x += 2;
    min_y -= 2;
    max_y += 2;

    // The voxel zero-roll fan centers its columns at the physical viewport
    // center. Expand symmetrically about the output projection pivot so the
    // scratch frame's center is the same world-ray center, then quantize the
    // allocation to avoid shape thrashing during smooth roll motion.
    let horizontal_radius = (pivot_x - min_x).max(max_x - pivot_x).max(1) + 1;
    let vertical_radius = (pivot_y - min_y).max(max_y - pivot_y).max(1) + 1;
    let quantize = |extent: i64| ((extent as usize) + 31) & !31;
    let source_width = quantize(horizontal_radius * 2).max(2);
    let source_height = quantize(vertical_radius * 2).max(2);
    let origin_x = pivot_x - (source_width as i64) / 2;
    let origin_y = pivot_y - (source_height as i64) / 2;
    Some((source_width, source_height, origin_x, origin_y))
}

/// Composite one viewport from an overscanned source frame directly into an
/// existing output frame. `source_origin_x/y` are the output-frame
/// coordinates represented by source pixel `(0,0)`, and `pivot_x/y` are the
/// unpitched oracle projection-center coordinates in output-frame space.
/// Pixels outside the clipped destination viewport are untouched so cockpit
/// or overlay content is preserved. Unmapped samples become transparent sky
/// (pixel zero, far depth); the overscan geometry helper is sized to make
/// that a rounding safeguard rather than an ordinary edge case.
#[allow(clippy::too_many_arguments)]
pub fn shear_roll_viewport_into(
    source: &Frame,
    dest: &mut Frame,
    composite: &crate::poly::RollComposite,
    viewport_x: i64,
    viewport_y: i64,
    viewport_width: i64,
    viewport_height: i64,
    source_origin_x: i64,
    source_origin_y: i64,
    pivot_x: i64,
    pivot_y: i64,
) {
    let dest_width = dest.width as i64;
    let dest_height = dest.height as i64;
    let src_width = source.width as i64;
    let src_height = source.height as i64;
    let left = viewport_x.max(0);
    let top = viewport_y.max(0);
    let right = (viewport_x + viewport_width).min(dest_width);
    let bottom = (viewport_y + viewport_height).min(dest_height);
    if left >= right || top >= bottom {
        return;
    }
    let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
    for y in top..bottom {
        let offset_y = y - pivot_y;
        let row_base_x = inv_01 * offset_y + (1i64 << 29);
        let row_base_y = inv_11 * offset_y + (1i64 << 29);
        for x in left..right {
            let offset_x = x - pivot_x;
            let output_sample_x = pivot_x + ((inv_00 * offset_x + row_base_x) >> 30);
            let output_sample_y = pivot_y + ((inv_10 * offset_x + row_base_y) >> 30);
            let sample_x = output_sample_x - source_origin_x;
            let sample_y = output_sample_y - source_origin_y;
            let dest_index = (y * dest_width + x) as usize;
            if sample_x >= 0 && sample_x < src_width && sample_y >= 0 && sample_y < src_height {
                let src_index = (sample_y * src_width + sample_x) as usize;
                dest.pixels[dest_index] = source.pixels[src_index];
                dest.depth[dest_index] = source.depth[src_index];
            } else {
                dest.pixels[dest_index] = 0;
                dest.depth[dest_index] = u32::MAX;
            }
        }
    }
}

/// Forward mapping of one point in the overscanned source frame to
/// its position in the cropped output frame - the exact inverse of the
/// per-pixel mapping `shear_roll_frame` applies, in the same integer
/// rounding. World-space decorators (HUD waypoint stakes, target markers)
/// that are composited AFTER the roll pass must use this transform; a
/// plain rotation by the roll angle is a different geometric transform
/// than the oracle's focal-scaling/shear composite and slides against the
/// terrain at every nonzero bank.
#[allow(clippy::too_many_arguments)]
pub fn shear_roll_forward_point(
    source_x: i64,
    source_y: i64,
    source_center_x: i64,
    source_center_y: i64,
    dest_center_x: i64,
    dest_center_y: i64,
    composite: &crate::poly::RollComposite,
) -> (i32, i32) {
    // Forward order follows the oracle projection: focal scaling, then
    // vertical shear of the column, then horizontal shear of the resulting
    // row - composed here as the single affine forward matrix.
    let source_offset_x = source_x - source_center_x;
    let source_offset_y = source_y - source_center_y;
    let [fwd_00, fwd_01, fwd_10, fwd_11] = composite.fwd;
    let out_x = ((fwd_00 * source_offset_x + fwd_01 * source_offset_y + (1i64 << 29)) >> 30)
        + dest_center_x;
    let out_y = ((fwd_10 * source_offset_x + fwd_11 * source_offset_y + (1i64 << 29)) >> 30)
        + dest_center_y;
    (out_x as i32, out_y as i32)
}

/// Rotate the framebuffer in place around its center - the camera-roll
/// post-pass. The voxel projection marches axis-aligned screen columns
/// and cannot natively tilt, so roll is applied to the finished image:
/// for each destination pixel, inverse-map to the source sample (nearest
/// - the palette forbids interpolation). Pure integer trig, bit-exact
/// across platforms. Out-of-frame regions fill with index 0.
///
/// This is our own compositor design, not an oracle structure - the
/// oracle's projection path is different and its roll presentation is a
/// decode open item.
pub fn rotate_frame(frame: &mut Frame, angle: u32) {
    if angle == 0 {
        return;
    }
    let width = frame.width as i64;
    let height = frame.height as i64;
    let center_x = width / 2;
    let center_y = height / 2;
    // inverse rotation: dest(x,y) ← src(R(-angle)·(x-cx,y-cy) + c)
    let sin_angle = sin32(angle); // 2.30 fixed
    let cos_angle = cos32(angle);
    let source_pixels = frame.pixels.clone();
    for y in 0..height {
        for x in 0..width {
            let offset_x = x - center_x;
            let offset_y = y - center_y;
            // rotate by -angle: sx = dx·cos + dy·sin, sy = -dx·sin + dy·cos
            let sample_x = center_x + ((offset_x * cos_angle + offset_y * sin_angle) >> 30);
            let sample_y = center_y + ((-offset_x * sin_angle + offset_y * cos_angle) >> 30);
            let pixel_index = (y * width + x) as usize;
            frame.pixels[pixel_index] =
                if sample_x >= 0 && sample_x < width && sample_y >= 0 && sample_y < height {
                    source_pixels[(sample_y * width + sample_x) as usize]
                } else {
                    0
                };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inverse_output_sample(
        composite: &crate::poly::RollComposite,
        pivot_x: i64,
        pivot_y: i64,
        x: i64,
        y: i64,
    ) -> (i64, i64) {
        let offset_x = x - pivot_x;
        let offset_y = y - pivot_y;
        let [inv_00, inv_01, inv_10, inv_11] = composite.inv;
        (
            pivot_x + ((inv_00 * offset_x + inv_01 * offset_y + (1i64 << 29)) >> 30),
            pivot_y + ((inv_10 * offset_x + inv_11 * offset_y + (1i64 << 29)) >> 30),
        )
    }

    #[test]
    fn overscan_viewport_geometry_covers_every_inverse_mapped_pixel() {
        for roll in [0x0100_0000u32, 0x0800_0000, 0x1000_0000, 0xf000_0000] {
            let composite = crate::poly::roll_composite_transform(160, 120, roll);
            let viewport = (17i64, 23i64, 101i64, 61i64);
            let pivot = (80i64, 53i64);
            let Some((source_width, source_height, origin_x, origin_y)) =
                roll_overscan_viewport_geometry(
                    160,
                    120,
                    viewport.0,
                    viewport.1,
                    viewport.2,
                    viewport.3,
                    pivot.0,
                    pivot.1,
                    &composite,
                )
            else {
                panic!("nonempty viewport must produce overscan geometry")
            };
            assert_eq!(
                origin_x + source_width as i64 / 2,
                pivot.0,
                "the scratch horizontal center must remain the output projection pivot"
            );
            assert_eq!(
                origin_y + source_height as i64 / 2,
                pivot.1,
                "the scratch vertical center must remain the output projection pivot"
            );
            for y in viewport.1..viewport.1 + viewport.3 {
                for x in viewport.0..viewport.0 + viewport.2 {
                    let (sample_x, sample_y) =
                        inverse_output_sample(&composite, pivot.0, pivot.1, x, y);
                    let source_x = sample_x - origin_x;
                    let source_y = sample_y - origin_y;
                    assert!(
                        source_x >= 0
                            && source_x < source_width as i64
                            && source_y >= 0
                            && source_y < source_height as i64,
                        "roll {roll:#x} output ({x},{y}) samples source ({source_x},{source_y}) outside {source_width}x{source_height} at origin ({origin_x},{origin_y})"
                    );
                }
            }
        }
    }

    #[test]
    fn forward_point_round_trips_through_the_viewport_inverse_map() {
        let composite = crate::poly::high_precision_roll_composite_transform(0x1000_0000);
        let pivot_x = 80i64;
        let pivot_y = 53i64;
        for source_y in pivot_y - 30..=pivot_y + 30 {
            for source_x in pivot_x - 40..=pivot_x + 40 {
                let (dest_x, dest_y) = shear_roll_forward_point(
                    source_x,
                    source_y,
                    pivot_x,
                    pivot_y,
                    pivot_x,
                    pivot_y,
                    &composite,
                );
                let (round_trip_x, round_trip_y) = inverse_output_sample(
                    &composite,
                    pivot_x,
                    pivot_y,
                    dest_x as i64,
                    dest_y as i64,
                );
                assert!(
                    (round_trip_x - source_x).abs() <= 1
                        && (round_trip_y - source_y).abs() <= 1,
                    "source ({source_x},{source_y}) forward-mapped to ({dest_x},{dest_y}) and inverse-mapped to ({round_trip_x},{round_trip_y})"
                );
            }
        }
    }

    #[test]
    fn viewport_compositor_preserves_pixels_outside_the_clip_rect() {
        let mut source = Frame::new(32, 32);
        for y in 0..32usize {
            for x in 0..32usize {
                source.pixels[y * 32 + x] = (x + y) as u8;
                source.depth[y * 32 + x] = (x * 32 + y) as u32;
            }
        }
        let mut dest = Frame::new(40, 30);
        dest.pixels.fill(99);
        dest.depth.fill(77);
        let composite = crate::poly::roll_composite_transform(40, 30, 0x0800_0000);
        shear_roll_viewport_into(
            &source,
            &mut dest,
            &composite,
            5,
            4,
            20,
            10,
            -3,
            -2,
            20,
            15,
        );
        for y in 0..30usize {
            for x in 0..40usize {
                let inside = x >= 5 && x < 25 && y >= 4 && y < 14;
                let index = y * 40 + x;
                if !inside {
                    assert_eq!(dest.pixels[index], 99);
                    assert_eq!(dest.depth[index], 77);
                }
            }
        }
    }
}
