//! Jitter probe v2: measure GEOMETRIC (depth-buffer) noise response of the
//! terrain renderer to small camera perturbations, per input channel, at
//! level vs banked base attitudes. Diagnostic harness only - prints stats,
//! writes no files.
//!
//! Metric: render a reference frame, then a frame with one camera channel
//! perturbed by +delta. Report the fraction of terrain-covered pixels whose
//! depth changed, and the mean absolute depth change. A geometrically
//! coherent renderer responds smoothly and proportionally; quantization
//! instability shows as large responses to sub-quantum inputs.

use cg_render::{render_full_serial, Camera, Frame, RenderParams, Terrain};

fn build_terrain(size: usize) -> Terrain {
    let mut heights = vec![0u8; size * size];
    let mut colors = vec![0u8; size * size];
    for z in 0..size {
        for x in 0..size {
            let fx = x as f64 / size as f64;
            let fz = z as f64 / size as f64;
            let hills = 10.0 * (fx * 6.28318 * 3.0).sin() * (fz * 6.28318 * 2.0).cos()
                + 6.0 * (fx * 6.28318 * 7.0 + 1.7).sin() * (fz * 6.28318 * 5.0 + 0.4).cos();
            heights[z * size + x] = (34.0 + hills).clamp(2.0, 250.0) as u8;
            // Smooth macro-like coloring: response measures geometry, not
            // color hash noise.
            colors[z * size + x] = 20 + (heights[z * size + x] / 4);
        }
    }
    Terrain::new(size, &heights, &colors)
}

#[derive(Clone, Copy)]
struct Pose {
    x: i64,
    z: i64,
    alt: i64,
    yaw: u32,
    roll: u32,
    pitch: u32,
}

fn render_frame(terrain: &Terrain, width: usize, height: usize, pose: Pose) -> Frame {
    let mut frame = Frame::new(width, height);
    let cam = Camera {
        x: pose.x,
        z: pose.z,
        alt: pose.alt,
        angle: pose.yaw,
        roll: pose.roll,
        horizon: height as i32 / 2,
    };
    let params = RenderParams {
        camera_pitch: pose.pitch,
        ..RenderParams::default()
    };
    render_full_serial(&mut frame, terrain, &cam, &params, None, None);
    frame
}

const CELL_WORLD: f64 = 524288.0; // 2^19 object units per terrain cell
const HEIGHT_WORLD_PER_BYTE: f64 = 131072.0; // 2^17 object units per elevation byte
const DEPTH_PER_CELL: f64 = 64.0; // normalized shared-depth units per planar cell
const PINHOLE_SKY: f64 = -1.0;

fn angle_radians(angle: u32) -> f64 {
    (angle as f64 / 4294967296.0) * std::f64::consts::TAU
}

fn clamped_roll_radians(roll: u32) -> f64 {
    let clamped = (roll as i32).clamp(-0x2200_0000, 0x2200_0000);
    (clamped as f64 / 4294967296.0) * std::f64::consts::TAU
}

/// Continuous bilinear height of the same level-zero synthetic heightfield,
/// in object/world units. Height samples sit on the integer cell lattice,
/// matching the renderer's negative-ray-mip structural fallback.
fn bilinear_height_world(terrain: &Terrain, x: f64, z: f64) -> f64 {
    let size = terrain.size as i32;
    let gx = x / CELL_WORLD;
    let gz = z / CELL_WORLD;
    let x0f = gx.floor();
    let z0f = gz.floor();
    let fx = gx - x0f;
    let fz = gz - z0f;
    let x0 = (x0f as i32).rem_euclid(size);
    let z0 = (z0f as i32).rem_euclid(size);
    let x1 = (x0 + 1).rem_euclid(size);
    let z1 = (z0 + 1).rem_euclid(size);
    let h00 = terrain.height_at(x0, z0) as f64;
    let h10 = terrain.height_at(x1, z0) as f64;
    let h01 = terrain.height_at(x0, z1) as f64;
    let h11 = terrain.height_at(x1, z1) as f64;
    let hx0 = h00 + (h01 - h00) * fz;
    let hx1 = h10 + (h11 - h10) * fz;
    (hx0 + (hx1 - hx0) * fx) * HEIGHT_WORLD_PER_BYTE
}

/// Cast one continuous pinhole ray through the bilinear level-zero terrain.
/// `sx`/`sy` are canonical zero-roll center-relative pixel coordinates.
/// The returned distance is planar camera-forward depth in normalized shared
/// depth units (64 per terrain cell), matching `Frame::depth`.
#[allow(clippy::too_many_arguments)]
fn cast_pinhole_ray(
    terrain: &Terrain,
    pose: Pose,
    sx: f64,
    sy: f64,
    focal_x: f64,
    focal_y: f64,
    max_terrain_world: f64,
) -> f64 {
    let lateral = sx / focal_x;
    let yaw = angle_radians(pose.yaw);
    let yaw_sin = yaw.sin();
    let yaw_cos = yaw.cos();
    // Yaw zero looks along negative world z; screen right is positive x.
    let forward_x = -yaw_sin;
    let forward_z = -yaw_cos;
    let right_x = yaw_cos;
    let right_z = -yaw_sin;
    let dxdt = forward_x + lateral * right_x;
    let dzdt = forward_z + lateral * right_z;
    let pitch = angle_radians(pose.pitch);
    // Positive oracle pitch raises the ray-height seed (the horizon moves
    // downward). Down-screen canonical sy is a negative world-vertical slope.
    let dydt = pitch.tan() - sy / focal_y;

    let camera_x = pose.x as f64;
    let camera_z = pose.z as f64;
    let camera_y = pose.alt as f64;
    if dydt >= 0.0 && camera_y >= max_terrain_world {
        return PINHOLE_SKY;
    }

    let err_at = |t: f64| {
        let x = camera_x + dxdt * t;
        let z = camera_z + dzdt * t;
        camera_y + dydt * t - bilinear_height_world(terrain, x, z)
    };
    if err_at(0.0) <= 0.0 {
        return 0.0;
    }

    // The synthetic heightfield is smooth on multi-cell wavelengths. A
    // sixteenth-cell bracket plus bisection is far below both the renderer's
    // 1/32-cell initial march quantum and the 1/64-cell depth quantum.
    let step = CELL_WORLD / 16.0;
    let max_t = CELL_WORLD * 384.0;
    let mut lo = 0.0f64;
    let mut hi = step;
    while hi < max_t {
        if err_at(hi) <= 0.0 {
            for _ in 0..36 {
                let mid = (lo + hi) * 0.5;
                if err_at(mid) <= 0.0 {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            return (hi / CELL_WORLD) * DEPTH_PER_CELL;
        }
        lo = hi;
        hi += step;
    }
    PINHOLE_SKY
}

/// Floating-point pinhole reference frame. `oracle_shear` selects between
/// (false) exact anisotropic camera-roll rotation and (true) the oracle's
/// continuous shear+focal composite without roll-dependent integer rounding.
fn render_pinhole_reference(
    terrain: &Terrain,
    width: usize,
    height: usize,
    pose: Pose,
    oracle_shear: bool,
    oracle_effective_focal: bool,
) -> Vec<f64> {
    let (focal_x, focal_y) = if oracle_effective_focal {
        // Keep the oracle's static resolution/FOV focal calibration (q and
        // V/S at zero roll) while removing every roll-dependent integer
        // rounding boundary. This isolates the rolled shear chain rather
        // than re-litigating static width-floor focal truncation.
        let p = cg_render::camera::presentation_projection(width as i64, height as i64, 1, 4, 0);
        (65536.0 / p.q as f64, p.forward_step as f64 / p.s as f64)
    } else {
        (width as f64 / 2.0, height as f64 * 2.0 / 3.0)
    };
    let center_x = width as f64 / 2.0;
    let center_y = height as f64 / 2.0;
    let roll = clamped_roll_radians(pose.roll);
    let sin = roll.sin();
    let cos = roll.cos();
    let aspect_ratio = focal_x / focal_y;

    // Inverse mapping from final output pixel offsets to canonical zero-roll
    // pinhole coordinates. Exact camera roll is anisotropic rotation in
    // pixel coordinates because focal_x/focal_y are not equal at 320x200.
    let (i00, i01, i10, i11) = if oracle_shear {
        // Continuous form of the byte-decoded composite. AX/AY are the
        // nominal display aspect corrections, exactly reciprocal in real
        // arithmetic; A=sin/sqrt(2)*AY and B=sqrt(2)*sin*AX.
        let ax = (width as f64 * 3.0) / (height as f64 * 4.0);
        let ay = 1.0 / ax;
        let shear_a = sin / std::f64::consts::SQRT_2 * ay;
        let shear_b = std::f64::consts::SQRT_2 * sin * ax;
        let sec = 1.0 / cos;
        let m00 = sec * (1.0 - shear_a * shear_b);
        let m01 = -shear_b * cos;
        let m10 = shear_a * sec;
        let m11 = cos;
        let det = (m00 * m11 - m01 * m10).max(1e-12);
        (m11 / det, -m01 / det, -m10 / det, m00 / det)
    } else {
        (
            cos,
            aspect_ratio * sin,
            -sin / aspect_ratio,
            cos,
        )
    };

    let mut max_height = 0u8;
    for z in 0..terrain.size as i32 {
        for x in 0..terrain.size as i32 {
            max_height = max_height.max(terrain.height_at(x, z));
        }
    }
    let max_terrain_world = max_height as f64 * HEIGHT_WORLD_PER_BYTE;

    let mut out = vec![PINHOLE_SKY; width * height];
    // Rows are independent rays. This is a diagnostic example, not cg-core;
    // scoped row partitioning keeps the sweep runtime practical without any
    // ordering-dependent shared state.
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let row_chunks = workers.min(height).max(1);
    let rows_per_chunk = height.div_ceil(row_chunks);
    std::thread::scope(|scope| {
        for (chunk_index, chunk) in out.chunks_mut(rows_per_chunk * width).enumerate() {
            scope.spawn(move || {
                let first_row = chunk_index * rows_per_chunk;
                for (local_index, pixel) in chunk.iter_mut().enumerate() {
                    let row = first_row + local_index / width;
                    let col = local_index % width;
                    if row >= height {
                        break;
                    }
                    let ox = col as f64 - center_x;
                    let oy = row as f64 - center_y;
                    let sx = i00 * ox + i01 * oy;
                    let sy = i10 * ox + i11 * oy;
                    *pixel = cast_pinhole_ray(
                        terrain,
                        pose,
                        sx,
                        sy,
                        focal_x,
                        focal_y,
                        max_terrain_world,
                    );
                }
            });
        }
    });
    out
}

/// Continuous-reference response to a perturbation. Because depths are not
/// quantized, the useful noise metrics are mean/p95 absolute change and the
/// fraction exceeding one normalized depth unit (1/64 cell).
fn pinhole_noise_stats(a: &[f64], b: &[f64], width: usize, height: usize) -> (f64, f64, f64, f64) {
    let mut sum = 0.0;
    let mut covered = 0usize;
    let mut over_one = 0usize;
    let mut diffs = Vec::new();
    for row in height / 4..height {
        for col in 0..width {
            let idx = row * width + col;
            if a[idx] >= 0.0 && b[idx] >= 0.0 {
                let d = (a[idx] - b[idx]).abs();
                covered += 1;
                sum += d;
                if d > 1.0 {
                    over_one += 1;
                }
                diffs.push(d);
            }
        }
    }
    diffs.sort_by(|x, y| x.total_cmp(y));
    let p95 = if diffs.is_empty() { 0.0 } else { diffs[(diffs.len() * 95 / 100).min(diffs.len() - 1)] };
    (
        sum / covered.max(1) as f64,
        p95,
        over_one as f64 / covered.max(1) as f64,
        covered as f64,
    )
}

/// Absolute implementation-vs-pinhole depth error. Optionally restricts to
/// depths in front of the mip0 crossing so the oracle mip pyramid and
/// negative-mip reconstruction do not masquerade as projection error.
fn impl_pinhole_error_stats(
    frame: &Frame,
    reference: &[f64],
    near_only: bool,
    even_columns_only: bool,
) -> (usize, f64, f64, f64, f64) {
    let width = frame.width;
    let height = frame.height;
    let mip0_depth = 176.0 * DEPTH_PER_CELL;
    let mut diffs = Vec::new();
    for row in height / 4..height {
        for col in 0..width {
            if even_columns_only && (col & 1) != 0 {
                continue;
            }
            let idx = row * width + col;
            let rd = reference[idx];
            let id = frame.depth[idx];
            if id != u32::MAX && rd >= 0.0 {
                if near_only && (id as f64 >= mip0_depth || rd >= mip0_depth) {
                    continue;
                }
                diffs.push((id as f64 - rd).abs());
            }
        }
    }
    diffs.sort_by(|x, y| x.total_cmp(y));
    let covered = diffs.len();
    let mean = diffs.iter().sum::<f64>() / covered.max(1) as f64;
    let median = if covered == 0 { 0.0 } else { diffs[covered / 2] };
    let p90 = if covered == 0 { 0.0 } else { diffs[(covered * 9 / 10).min(covered - 1)] };
    let within64 = diffs.iter().filter(|&&d| d <= 64.0).count() as f64 / covered.max(1) as f64;
    (covered, mean, median, p90, within64)
}

/// Compare a rolled implementation frame with the zero-roll implementation
/// frame after inverse-mapping output pixels through a supplied 2x2 screen
/// transform. Nearest-neighbor depth sampling avoids inventing occlusion
/// values across depth discontinuities.
fn unrotated_impl_response(
    zero: &Frame,
    rolled: &Frame,
    inverse: (f64, f64, f64, f64),
) -> (f64, f64, usize) {
    let width = zero.width;
    let height = zero.height;
    let center_x = width as f64 / 2.0;
    let center_y = height as f64 / 2.0;
    let (i00, i01, i10, i11) = inverse;
    let mut changed = 0usize;
    let mut covered = 0usize;
    let mut sum_abs = 0u64;
    for row in height / 4..height {
        for col in 0..width {
            let ox = col as f64 - center_x;
            let oy = row as f64 - center_y;
            let sx = i00 * ox + i01 * oy + center_x;
            let sy = i10 * ox + i11 * oy + center_y;
            let zc = sx.round() as i32;
            let zr = sy.round() as i32;
            if zc < 0 || zc >= width as i32 || zr < 0 || zr >= height as i32 {
                continue;
            }
            let a = zero.depth[zr as usize * width + zc as usize];
            let b = rolled.depth[row * width + col];
            if a != u32::MAX && b != u32::MAX {
                covered += 1;
                if a != b {
                    changed += 1;
                    sum_abs += (a as i64 - b as i64).unsigned_abs();
                }
            }
        }
    }
    (
        changed as f64 / covered.max(1) as f64,
        sum_abs as f64 / changed.max(1) as f64,
        covered,
    )
}

fn exact_roll_inverse(width: usize, height: usize, roll: u32) -> (f64, f64, f64, f64) {
    let theta = clamped_roll_radians(roll);
    let sin = theta.sin();
    let cos = theta.cos();
    let ratio = (width as f64 / 2.0) / (height as f64 * 2.0 / 3.0);
    (cos, ratio * sin, -sin / ratio, cos)
}

fn oracle_shear_inverse(width: usize, height: usize, roll: u32) -> (f64, f64, f64, f64) {
    let theta = clamped_roll_radians(roll);
    let sin = theta.sin();
    let cos = theta.cos();
    let ax = (width as f64 * 3.0) / (height as f64 * 4.0);
    let ay = 1.0 / ax;
    let shear_a = sin / std::f64::consts::SQRT_2 * ay;
    let shear_b = std::f64::consts::SQRT_2 * sin * ax;
    let sec = 1.0 / cos;
    let m00 = sec * (1.0 - shear_a * shear_b);
    let m01 = -shear_b * cos;
    let m10 = shear_a * sec;
    let m11 = cos;
    let det = (m00 * m11 - m01 * m10).max(1e-12);
    (m11 / det, -m01 / det, -m10 / det, m00 / det)
}

/// Depth-change statistics in the terrain band between two frames.
fn depth_response(a: &Frame, b: &Frame) -> (f64, f64) {
    let width = a.width;
    let height = a.height;
    let mut changed = 0usize;
    let mut covered = 0usize;
    let mut sum_abs = 0u64;
    for row in height / 4..height {
        for col in 0..width {
            let idx = row * width + col;
            let ca = a.depth[idx];
            let cb = b.depth[idx];
            if ca != u32::MAX && cb != u32::MAX {
                covered += 1;
                if ca != cb {
                    changed += 1;
                    sum_abs += (ca as i64 - cb as i64).unsigned_abs();
                }
            }
        }
    }
    (
        changed as f64 / covered.max(1) as f64,
        sum_abs as f64 / changed.max(1) as f64,
    )
}

/// Same for pixel bytes in the terrain band.
fn pixel_change_fraction(a: &Frame, b: &Frame) -> f64 {
    let width = a.width;
    let height = a.height;
    let mut changed = 0usize;
    let mut covered = 0usize;
    for row in height / 4..height {
        for col in 0..width {
            let idx = row * width + col;
            if a.depth[idx] != u32::MAX && b.depth[idx] != u32::MAX {
                covered += 1;
                if a.pixels[idx] != b.pixels[idx] {
                    changed += 1;
                }
            }
        }
    }
    changed as f64 / covered.max(1) as f64
}

fn deg(degrees: f64) -> u32 {
    (degrees / 360.0 * 4294967296.0) as i64 as u32
}

/// Exact mirror of the rolled-terrain integer constant chain in voxel.rs,
/// plus the neighboring vertical-focal and mip-threshold quanta whose integer
/// crossings are easy to confuse with shear-constant crossings.
#[derive(Clone, Copy, Debug, Default)]
struct RollConstantProbe {
    a2: i64,
    b2_raw: i64,
    b2: i64,
    e2: i64,
    e6: i64,
    column_count: i64,
    horizontal_center_q16: i64,
    a92_lateral: i64,
    s_vertical: i32,
    mip_threshold: i64,
    mip0_crossing_cells: i64,
}

fn roll_constant_probe(width: usize, height: usize, roll: u32) -> RollConstantProbe {
    let width = width as i64;
    let viewport_width = width;
    let viewport_height = height as i64;
    let projection = cg_render::camera::presentation_projection(width, viewport_height, 1, 4, roll);
    let rollsec = if projection.roll_cos31 > 0 {
        ((((0x8000i64) << 32) + ((projection.roll_cos31 as i64) >> 1)) / projection.roll_cos31 as i64) as i32
    } else {
        0
    };
    let tan24 = (projection.roll_sin31 as i64 * rollsec as i64) >> 23;
    let q2 = (projection.q as i64 * projection.forward_step as i64) >> 16;
    let sqrt_term = (tan24 * 0x16a0_9e6i64) >> 32;
    let a2 = ((sqrt_term * q2) + 0x1_0000) >> 17;
    let ax = cg_render::camera::aspect_x(width, viewport_height) as i64;
    let t1 = (ax * tan24) >> 24;
    let t2 = (t1 * projection.roll_cos31 as i64) >> 31;
    let b2_raw = (t2 * 0x1_6a0ai64) >> 16;
    let b2 = b2_raw >> 8;
    let a6 = -(viewport_height - 1) * b2;
    let sign_mask = a6 >> 63;
    let e6 = ((a6 ^ sign_mask) << 8) + (viewport_width << 16);
    let e2 = e6 >> 8;
    let column_count = ((e6 + 0x8000) >> 16) + 1;
    let horizontal_center_q16 = (e6 - 1) >> 1;

    let rollcos2 = (projection.roll_cos31 as u32).wrapping_mul(2) as u64;
    let q_spread_high = (((projection.q as u32 as u64) * rollcos2) >> 32) as i64;
    let a92_lateral = (q_spread_high * projection.forward_step as i64) >> 16;
    let product = (projection.s as u32 as u64) * 0xb000u64;
    let threshold_seed = ((product >> 7) as u32) as u64;
    let mip_threshold = ((threshold_seed * (projection.roll_cos31 as u32) as u64) >> 32) as i64;

    RollConstantProbe {
        a2,
        b2_raw,
        b2,
        e2,
        e6,
        column_count,
        horizontal_center_q16,
        a92_lateral,
        s_vertical: projection.s,
        mip_threshold,
        mip0_crossing_cells: cg_render::voxel::mip0_crossing_cells(0xb000, roll),
    }
}

fn print_constant_pair(width: usize, height: usize, base_roll_deg: f64, noise: u32) {
    let base_roll = deg(base_roll_deg);
    let before = roll_constant_probe(width, height, base_roll);
    let after = roll_constant_probe(width, height, base_roll.wrapping_add(noise));
    println!(
        "  roll {base_roll_deg:5.2}: a2 {:3}->{:3} ({:+}), b2raw {:5}->{:5}, b2 {:3}->{:3} ({:+}), e2 {:6}->{:6}, e6 {:9}->{:9}, cols {:3}->{:3}, center {:9}->{:9}, a92 {:4}->{:4} ({:+}), S {:4}->{:4} ({:+}), mipthr {:6}->{:6} ({:+}), mip0 {}->{}",
        before.a2,
        after.a2,
        after.a2 - before.a2,
        before.b2_raw,
        after.b2_raw,
        before.b2,
        after.b2,
        after.b2 - before.b2,
        before.e2,
        after.e2,
        before.e6,
        after.e6,
        before.column_count,
        after.column_count,
        before.horizontal_center_q16,
        after.horizontal_center_q16,
        before.a92_lateral,
        after.a92_lateral,
        after.a92_lateral - before.a92_lateral,
        before.s_vertical,
        after.s_vertical,
        after.s_vertical - before.s_vertical,
        before.mip_threshold,
        after.mip_threshold,
        after.mip_threshold - before.mip_threshold,
        before.mip0_crossing_cells,
        after.mip0_crossing_cells,
    );
}

fn main() {
    let size = 256usize;
    let terrain = build_terrain(size);
    let mut width = 320usize;
    let mut height = 200usize;
    let mut include_pinhole_reference = true;
    let mut sweep_step_degrees = 0.25f64;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--no-reference" {
            include_pinhole_reference = false;
        } else if let Some(value) = arg.strip_prefix("--width=") {
            width = value.parse().expect("--width must be a positive integer");
        } else if let Some(value) = arg.strip_prefix("--height=") {
            height = value.parse().expect("--height must be a positive integer");
        } else if let Some(value) = arg.strip_prefix("--sweep-step=") {
            sweep_step_degrees = value.parse().expect("--sweep-step must be numeric degrees");
        } else {
            panic!("unknown jitter_probe argument {arg}; use --width=N --height=N --sweep-step=D --no-reference");
        }
    }
    assert!(width > 0 && height > 0, "probe dimensions must be nonzero");
    assert!(sweep_step_degrees > 0.0, "sweep step must be positive");
    println!("probe dimensions: {width}x{height}");
    let zero_projection = cg_render::camera::presentation_projection(width as i64, height as i64, 1, 4, 0);
    let ideal_q = 131072.0 / width as f64;
    let terrain_focal = zero_projection.terrain_vertical_focal_q16() as f64 / 65536.0;
    let object_x_focal = zero_projection.kx as f64 / 256.0;
    let object_y_focal = zero_projection.ky.unsigned_abs() as f64 / 256.0;
    println!("== zero-roll resolution quanta ==");
    println!(
        "  q {} vs ideal {:.3}; terrain vertical focal {:.3}, object x {:.3}, object y {:.3}, x/y mismatch {:.2}%",
        zero_projection.q,
        ideal_q,
        terrain_focal,
        object_x_focal,
        object_y_focal,
        (object_x_focal / object_y_focal - 1.0) * 100.0,
    );
    println!(
        "  approximate one-quantum screen effects: a2 edge {:.2} px, b2 bottom {:.2} px, S edge {:.2} px",
        width as f64 / (2.0 * zero_projection.s as f64),
        height as f64 / 256.0,
        height as f64 / (2.0 * zero_projection.s as f64),
    );

    let base_pose = Pose {
        x: 128 << 19,
        z: 170 << 19,
        alt: 100 << 17,
        yaw: 0,
        roll: 0,
        pitch: 0,
    };

    if include_pinhole_reference {
    println!("== floating-point pinhole reference: geometric validation ==");
    println!("depth units are 64/planar cell; near error filters both depths to <176 cells (mip0 crossing)");
    let zero_impl = render_frame(&terrain, width, height, base_pose);
    let zero_ideal = render_pinhole_reference(&terrain, width, height, base_pose, false, false);
    let zero_reference = render_pinhole_reference(&terrain, width, height, base_pose, false, true);
    for (label, reference) in [("ideal-focal", &zero_ideal), ("oracle-focal", &zero_reference)] {
        let (n, mean, median, p90, within64) = impl_pinhole_error_stats(&zero_impl, reference, true, true);
        let (an, amean, amedian, ap90, awithin64) = impl_pinhole_error_stats(&zero_impl, reference, false, true);
        println!(
            "  zero-roll {label}: near n={n} mean {mean:6.2} med {median:6.2} p90 {p90:6.2} within64 {:5.1}% | all n={an} mean {amean:6.2} med {amedian:6.2} p90 {ap90:6.2} within64 {:5.1}%",
            within64 * 100.0,
            awithin64 * 100.0,
        );
    }

    for &base_roll_deg in &[6.5f64, 15.0, 25.0, 45.0] {
        let mut pose = base_pose;
        pose.roll = deg(base_roll_deg);
        let mut noisy_pose = pose;
        noisy_pose.roll = noisy_pose.roll.wrapping_add(deg(0.02));
        let implementation = render_frame(&terrain, width, height, pose);
        let noisy_implementation = render_frame(&terrain, width, height, noisy_pose);
        let rotation_reference = render_pinhole_reference(&terrain, width, height, pose, false, false);
        let shear_reference = render_pinhole_reference(&terrain, width, height, pose, true, false);
        let rotation_noisy = render_pinhole_reference(&terrain, width, height, noisy_pose, false, false);
        let shear_noisy = render_pinhole_reference(&terrain, width, height, noisy_pose, true, false);

        let (rn, rmean, rmedian, rp90, rwithin64) =
            impl_pinhole_error_stats(&implementation, &rotation_reference, true, true);
        let (sn, smean, smedian, sp90, swithin64) =
            impl_pinhole_error_stats(&implementation, &shear_reference, true, true);
        let (_an, amean, amedian, ap90, awithin64) =
            impl_pinhole_error_stats(&implementation, &shear_reference, false, true);
        println!("-- pinhole comparison at roll {base_roll_deg:5.2} deg (even lanes) --");
        println!(
            "  exact-rotation reference: near n={rn} mean {rmean:6.2} med {rmedian:6.2} p90 {rp90:6.2} within64 {:5.1}%",
            rwithin64 * 100.0,
        );
        println!(
            "  continuous-shear reference: near n={sn} mean {smean:6.2} med {smedian:6.2} p90 {sp90:6.2} within64 {:5.1}% | all mean {amean:6.2} med {amedian:6.2} p90 {ap90:6.2} within64 {:5.1}%",
            swithin64 * 100.0,
            awithin64 * 100.0,
        );
        let (geo_mean, geo_p95, geo_gt1, geo_cov) =
            pinhole_noise_stats(&rotation_reference, &shear_reference, width, height);
        println!(
            "  pure shear-vs-rotation reference difference at this roll: mean {geo_mean:6.2} p95 {geo_p95:6.2} >1u {:5.1}% (n {:.0})",
            geo_gt1 * 100.0,
            geo_cov,
        );

        let (rot_mean, rot_p95, rot_gt1, rot_cov) =
            pinhole_noise_stats(&rotation_reference, &rotation_noisy, width, height);
        let (shear_mean, shear_p95, shear_gt1, shear_cov) =
            pinhole_noise_stats(&shear_reference, &shear_noisy, width, height);
        let (impl_frac, impl_mean) = depth_response(&implementation, &noisy_implementation);
        println!(
            "  +0.02 deg continuous pinhole response: exact mean {rot_mean:6.3} p95 {rot_p95:6.3} >1u {:5.2}% (n {:.0}) | shear mean {shear_mean:6.3} p95 {shear_p95:6.3} >1u {:5.2}% (n {:.0}) | implementation integer-depth churn {:5.1}% mean|dz| {:6.1}",
            rot_gt1 * 100.0,
            rot_cov,
            shear_gt1 * 100.0,
            shear_cov,
            impl_frac * 100.0,
            impl_mean,
        );

        let exact_inverse = exact_roll_inverse(width, height, pose.roll);
        let shear_inverse = oracle_shear_inverse(width, height, pose.roll);
        let (rot_frac, rot_mean_depth, rot_cov) = unrotated_impl_response(&zero_impl, &implementation, exact_inverse);
        let (shear_frac, shear_mean_depth, shear_cov) = unrotated_impl_response(&zero_impl, &implementation, shear_inverse);
        println!(
            "  implementation vs zero-roll frame after inverse transform: exact-rotation churn {:5.1}% mean|dz| {:6.1} (n {}) | continuous-shear churn {:5.1}% mean|dz| {:6.1} (n {})",
            rot_frac * 100.0,
            rot_mean_depth,
            rot_cov,
            shear_frac * 100.0,
            shear_mean_depth,
            shear_cov,
        );
    }
    }

    println!("== integer-constant flips for representative dead-zone/cliff angles, +0.02 deg ==");
    for &angle in &[5.25f64, 6.25, 6.5, 7.0, 9.75, 11.0, 15.0, 20.5, 23.0, 25.75, 29.5] {
        print_constant_pair(width, height, angle, deg(0.02));
    }

    println!("== geometric noise response: reference vs reference+single-step perturbation ==");
    println!("depth-change% = fraction of terrain pixels with changed depth; mean|dz| in depth units");
    for &base_roll_deg in &[0.0f64, 15.0, 25.0] {
        let mut pose = base_pose;
        pose.roll = deg(base_roll_deg);
        let reference = render_frame(&terrain, width, height, pose);
        println!("-- base roll {base_roll_deg} deg --");

        // Roll noise channel
        for &delta_deg in &[0.02f64, 0.1] {
            let mut p = pose;
            p.roll = pose.roll.wrapping_add(deg(delta_deg));
            let test = render_frame(&terrain, width, height, p);
            let (frac, mean) = depth_response(&reference, &test);
            let pix = pixel_change_fraction(&reference, &test);
            println!(
                "  roll +{delta_deg:5.2} deg : depth-change {:5.1}% mean|dz| {:7.1}  pixel-change {:5.1}%",
                frac * 100.0,
                mean,
                pix * 100.0
            );
        }
        // Pitch noise channel: full-circle units, 0.02/0.1 deg
        for &delta_deg in &[0.02f64, 0.1] {
            let mut p = pose;
            p.pitch = pose.pitch.wrapping_add(deg(delta_deg));
            let test = render_frame(&terrain, width, height, p);
            let (frac, mean) = depth_response(&reference, &test);
            let pix = pixel_change_fraction(&reference, &test);
            println!(
                "  pitch+{delta_deg:5.2} deg : depth-change {:5.1}% mean|dz| {:7.1}  pixel-change {:5.1}%",
                frac * 100.0,
                mean,
                pix * 100.0
            );
        }
        // Altitude noise channel: small world-unit steps. One elevation byte
        // is 1<<17 world units at scale 20; test 1/64 and 1/16 of a byte.
        for &delta_alt in &[1i64 << 11, 1 << 13] {
            let mut p = pose;
            p.alt = pose.alt + delta_alt;
            let test = render_frame(&terrain, width, height, p);
            let (frac, mean) = depth_response(&reference, &test);
            let pix = pixel_change_fraction(&reference, &test);
            println!(
                "  alt +{delta_alt:6} units: depth-change {:5.1}% mean|dz| {:7.1}  pixel-change {:5.1}%",
                frac * 100.0,
                mean,
                pix * 100.0
            );
        }
        // Horizontal position noise: fractions of a cell (2^19 per cell).
        for &delta_x in &[1i64 << 12, 1 << 14] {
            let mut p = pose;
            p.x = pose.x + delta_x;
            let test = render_frame(&terrain, width, height, p);
            let (frac, mean) = depth_response(&reference, &test);
            let pix = pixel_change_fraction(&reference, &test);
            println!(
                "  x  +{delta_x:6} units: depth-change {:5.1}% mean|dz| {:7.1}  pixel-change {:5.1}%",
                frac * 100.0,
                mean,
                pix * 100.0
            );
        }
    }

    // Depth-band distribution of churn for the worst case: is the churn
    // concentrated beyond the mip0 crossing (~170 cells -> depth ~170*64)
    // or spread uniformly including the near field?
    {
        let mut pose = base_pose;
        pose.roll = deg(15.0);
        let reference = render_frame(&terrain, width, height, pose);
        let mut p = pose;
        p.roll = pose.roll.wrapping_add(deg(0.02));
        let test = render_frame(&terrain, width, height, p);
        println!("== depth-band churn histogram, base roll 15 deg +0.02 deg noise ==");
        println!("(depth units: 64 per planar cell; mip0 crossing near 170 cells = depth ~10880)");
        let band = 2048u32;
        let mut counts = vec![0u32; 16];
        let mut totals = vec![0u32; 16];
        for row in height / 4..height {
            for col in 0..width {
                let idx = row * width + col;
                let da = reference.depth[idx];
                let db = test.depth[idx];
                if da != u32::MAX && db != u32::MAX {
                    let b = ((da as u32) / band).min(15) as usize;
                    totals[b] += 1;
                    if da != db {
                        counts[b] += 1;
                    }
                }
            }
        }
        for b in 0..16 {
            if totals[b] > 0 {
                println!(
                    "  depth {:5}..{:5} ({:3.0}..{:3.0} cells): churn {:5.1}%",
                    b as u32 * band,
                    b as u32 * band + band,
                    (b as u32 * band) as f64 / 64.0,
                    (b as u32 * band + band) as f64 / 64.0,
                    counts[b] as f64 / totals[b] as f64 * 100.0
                );
            }
        }
        // Also: row profile - which scanlines churn.
        println!("row profile (churn% per scanline band of 10 rows):");
        for r0 in (height / 4..height).step_by(10) {
            let mut ch = 0u32;
            let mut tot = 0u32;
            for row in r0..(r0 + 10).min(height) {
                for col in 0..width {
                    let idx = row * width + col;
                    if reference.depth[idx] != u32::MAX && test.depth[idx] != u32::MAX {
                        tot += 1;
                        if reference.depth[idx] != test.depth[idx] {
                            ch += 1;
                        }
                    }
                }
            }
            if tot > 0 {
                println!("  rows {:3}..{:3}: {:5.1}%", r0, r0 + 9, ch as f64 / tot as f64 * 100.0);
            }
        }
    }

    // Sweep base roll finely; a fixed +0.02deg roll perturbation should only
    // cause large depth churn where the integer mip-crossing chain sits near
    // a boundary. Print predicted boundaries of floor/ceil(176*cos(theta))
    // for comparison: integer crossings of 176*cos(theta) over 5..30deg.
    println!("== base-roll sweep: depth-change% for +0.02 deg roll noise ==");
    println!("predicted mip0-crossing integer boundaries (176*cos(theta) = k):");
    let mut bounds = Vec::new();
    for k in (153..=175).rev() {
        let theta = (k as f64 / 176.0).acos().to_degrees();
        if (5.0..=30.0).contains(&theta) {
            bounds.push(theta);
        }
    }
    print!("   angles:");
    for b in &bounds {
        print!(" {b:.2}");
    }
    println!();
    let noise = deg(0.02);
    let mut step = 5.0f64;
    while step <= 30.0 {
        let mut pose = base_pose;
        pose.roll = deg(step);
        let reference = render_frame(&terrain, width, height, pose);
        let mut p = pose;
        p.roll = pose.roll.wrapping_add(noise);
        let test = render_frame(&terrain, width, height, p);
        let (frac, _) = depth_response(&reference, &test);
        let pix = pixel_change_fraction(&reference, &test);
        let before = roll_constant_probe(width, height, pose.roll);
        let after = roll_constant_probe(width, height, p.roll);
        println!(
            "  roll {step:5.2} deg: depth-change {:5.1}%  pixel-change {:5.1}%  da2 {:+} db2 {:+} dS {:+} da92 {:+} dmipthr {:+} dmip0 {:+}",
            frac * 100.0,
            pix * 100.0,
            after.a2 - before.a2,
            after.b2 - before.b2,
            after.s_vertical - before.s_vertical,
            after.a92_lateral - before.a92_lateral,
            after.mip_threshold - before.mip_threshold,
            after.mip0_crossing_cells - before.mip0_crossing_cells,
        );
        step += sweep_step_degrees;
    }
}
