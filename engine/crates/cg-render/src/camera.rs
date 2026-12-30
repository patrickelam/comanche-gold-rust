//! Oracle camera/projection frame constants.
//!
//! These are the integer chains captured from `camera_ray_setup` and
//! `polymgr_vertex_project`: zoom is an angular full-scale, the horizontal
//! tangent quantum is width-floored before use, and terrain vertical/distance
//! accumulation shares the oracle `S` quantum. All arithmetic is integer-only.

/// Oracle unscaled center forward step in raycaster x/z units.
/// Horizontal raycaster units are raw world units shifted left by three, so
/// this is 1/32 terrain cell of planar forward depth per fine step.
pub const ORACLE_FORWARD_STEP: i64 = 1 << 17;

/// Per-frame oracle projection constants derived from one camera/viewport
/// state. Angles use full-circle = 2^32.
#[derive(Clone, Copy, Debug)]
pub struct OracleProjection {
    /// Width-floored horizontal tangent quantum (`DAT_0042994a`).
    pub q: i32,
    /// Terrain ray-height and distance quantum (`DAT_0042989a`, oracle `S`).
    pub s: i32,
    /// Oracle unscaled forward step `V` (`DAT_0042987e`) in raycaster x/z
    /// units. The normal runtime chain is `0x10000 << 1 = 0x20000`; keeping it
    /// beside `S` makes the terrain vertical focal ratio `V/S` explicit rather
    /// than implicitly equal to the polygon `KY` focal.
    pub forward_step: i32,
    /// Polygon horizontal projection coefficient (`DAT_00424454`, 8.8).
    pub kx: i32,
    /// Polygon vertical projection coefficient (`DAT_00424458`, 8.8).
    pub ky: i32,
    /// Low 32 bits of the aspect×q product (`DAT_00429956`).
    pub aspect_q_low: u32,
    /// Oracle object depth scale (`DAT_0042995a`) in the oracle's
    /// projection-dependent depth space.
    pub object_depth_scale_oracle: u32,
    /// Object depth scale converted into cg-render's normalized shared depth
    /// space (planar raw-world z >> 13). This preserves the oracle `-0xf000`
    /// near bias while keeping the framebuffer depth representation stable.
    pub object_depth_scale_normalized: u32,
    /// Clamped roll sine/cosine in the oracle amplitude-0x7fffffff format.
    pub roll_sin31: i32,
    pub roll_cos31: i32,
}

impl OracleProjection {
    /// Effective terrain vertical focal length in 16.16 pixels, `V/S`.
    /// This is the focal chain produced by the voxel march accumulator; it is
    /// deliberately not the polygon `KY` chain even though both derive from
    /// the same zoom scalar and aspect corrections.
    pub fn terrain_vertical_focal_q16(&self) -> i64 {
        if self.s <= 0 {
            return 0;
        }
        ((self.forward_step as i64) << 16) / self.s as i64
    }

    /// Effective polygon-object vertical focal length in 16.16 pixels,
    /// `|KY|/256`. `KY` itself is in oracle 8.8 screen scale, so the focal
    /// conversion to 16.16 is a shift left by eight.
    pub fn object_vertical_focal_q16(&self) -> i64 {
        (i64::from(self.ky).abs()) << 8
    }
}

/// Signed sine/cosine amplitude 0x7fffffff evaluated mathematically at the
/// exact input angle. This is the deterministic integer primitive used to
/// reconstruct the oracle's 512-entry rounded trig table entries.
fn trig31_exact(angle: u32) -> (i32, i32) {
    const Q: u32 = 60;
    const ONE_Q60: i128 = 1i128 << Q;
    // round(2π·2^60), the only irrational input constant. All use below is
    // deterministic integer arithmetic.
    const PI2_Q60: i128 = 7_244_019_458_077_122_560;

    fn sin_cos_positive_q60(theta: u32) -> (i128, i128) {
        // theta is a fraction of a full turn in units of 2^-32, reduced to
        // the inclusive range 0..45°. Convert to radians in Q60.
        let angle_radians_q60 = ((theta as i128 * PI2_Q60) >> 32) as i128;
        let x2 = (angle_radians_q60 * angle_radians_q60) >> Q;

        let mut sin_term = angle_radians_q60;
        let mut sin = angle_radians_q60;
        for n in 1..10i128 {
            sin_term = -((sin_term * x2) >> Q) / ((2 * n) * (2 * n + 1));
            sin += sin_term;
        }

        let mut cos_term = ONE_Q60;
        let mut cos = ONE_Q60;
        for n in 1..10i128 {
            cos_term = -((cos_term * x2) >> Q) / ((2 * n - 1) * (2 * n));
            cos += cos_term;
        }
        (sin, cos)
    }

    fn oracle_amplitude(v_q60: i128) -> i32 {
        // The baked oracle table is rounded at amplitude 2^31, not
        // 0x7fffffff. The two exact peaks are saturated asymmetrically in
        // the baked data and are handled by the cardinal fast path below.
        ((v_q60 * (1i128 << 31) + (1i128 << 59)) >> 60) as i32
    }

    if angle & ((1 << 30) - 1) == 0 {
        return match angle >> 30 {
            0 => (0, i32::MAX),
            1 => (i32::MAX, 0),
            // The baked oracle table stores `i32::MIN + 2` at the negative peak.
            2 => (0, -(i32::MAX - 1)),
            _ => (-(i32::MAX - 1), 0),
        };
    }

    let quadrant = angle >> 30;
    let mut theta = angle & ((1 << 30) - 1);
    let mut mirrored = false;
    if theta > 1 << 29 {
        theta = (1 << 30) - theta;
        mirrored = true;
    }
    let (mut sin_q60, mut cos_q60) = sin_cos_positive_q60(theta);
    if theta == 1 << 29 {
        // Exact octant symmetry: sin(π/4)=cos(π/4). The oracle table lookup
        // preserves that identity, and reciprocal projection chains depend on
        // it bit-for-bit (not merely within one floating-point ulp).
        let symmetric = (sin_q60 + cos_q60) / 2;
        sin_q60 = symmetric;
        cos_q60 = symmetric;
    }
    if mirrored {
        std::mem::swap(&mut sin_q60, &mut cos_q60);
    }
    let sin = oracle_amplitude(sin_q60);
    let cos = oracle_amplitude(cos_q60);
    match quadrant {
        0 => (sin, cos),
        1 => (cos, -sin),
        2 => (-sin, -cos),
        _ => (-cos, sin),
    }
}

/// Oracle signed sine/cosine amplitude 0x7fffffff.
///
/// `FUN_0045316a` does not evaluate sine at the exact input angle. It uses a
/// 512-entry full-circle table whose entries are spaced by `1 << 23` angle
/// units, then linearly interpolates the low 23 fraction bits with:
///
/// ```text
/// index = angle >> 23
/// fraction = (angle & 0x7fffff) << 8
/// value = table[index] - high32((table[index] - table[index + 1]) * fraction * 2)
/// ```
///
/// The cosine half of the result is the same table offset by one quarter
/// turn (128 entries). Table entries are rounded sine/cosine amplitudes, so
/// the deterministic integer evaluator above is used once to reconstruct the
/// table; interpolation itself then follows the oracle integer instruction
/// chain exactly.
pub fn trig31(angle: u32) -> (i32, i32) {
    use std::sync::OnceLock;

    static TABLE: OnceLock<[(i32, i32); 513]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        std::array::from_fn(|index| {
            if index == 512 {
                trig31_exact(0)
            } else {
                trig31_exact((index as u32) << 23)
            }
        })
    });

    fn interpolate(first: i32, next: i32, fraction: i32) -> i32 {
        let diff = i64::from(first) - i64::from(next);
        let product = diff.wrapping_mul(i64::from(fraction)).wrapping_mul(2);
        first.wrapping_sub((product >> 32) as i32)
    }

    let index = (angle >> 23) as usize;
    let fraction = ((angle & ((1 << 23) - 1)) << 8) as i32;
    let (sin0, cos0) = table[index];
    let (sin1, cos1) = table[index + 1];
    (
        interpolate(sin0, sin1, fraction),
        interpolate(cos0, cos1, fraction),
    )
}

/// Clamp roll exactly like the oracle camera copy at DAT_0041be50.
pub fn clamped_roll(roll: u32) -> u32 {
    (roll as i32).clamp(
        -(cg_mission::oracle_angle_turn_fraction(17, 128) as i32),
        cg_mission::oracle_angle_turn_fraction(17, 128) as i32,
    ) as u32
}

/// Clamped roll sine/cosine in the oracle amplitude-0x7fffffff format.
pub fn clamped_roll_trig31(roll: u32) -> (i32, i32) {
    trig31(clamped_roll(roll))
}

/// Oracle roll secant in 16.16 fixed point, including the truncating
/// half-cosine-rounded reciprocal division used by the byte-decoded chain.
/// Roll is clamped before trigonometry exactly as at DAT_0041be50.
pub fn oracle_rollsec16(roll: u32) -> i32 {
    let (_, roll_cos) = clamped_roll_trig31(roll);
    let roll_cos = roll_cos.max(1) as i64;
    ((((1i64 << 15) << 32) + (roll_cos >> 1)) / roll_cos) as i32
}

/// Reconstruct the oracle angular zoom scalar from cg-render's compatibility
/// interface. A nonzero denominator treats `fov_num/fov_den` as a fraction
/// of the full circle. A zero denominator treats `fov_num` as the oracle
/// scalar itself; `(0, 0)` remains the legacy default scalar. In every form
/// `angle = scalar >> 1` is the half-angle consumed by tangent.
pub fn zoom_scalar_from_fraction(fov_num: u32, fov_den: u32) -> u32 {
    if fov_den == 0 {
        return if fov_num == 0 {
            cg_mission::oracle_angle_turn_fraction(1, 4)
        } else {
            fov_num
        };
    }
    (((1u64 << 32) * fov_num as u64) / fov_den as u64) as u32
}

/// Zoom focal ratio in 16.16 fixed point relative to the default oracle
/// scalar. The exact angular chain makes this `cot(scalar >> 1)`; the default
/// 45° half-angle is exactly 1.0 because oracle sine and cosine are the same
/// table entry there.
pub fn zoom_focal_scale_q16(zoom_scalar: u32) -> i64 {
    let half_angle = zoom_scalar >> 1;
    let (sinf, cosf) = trig31(half_angle);
    if sinf <= 0 {
        return i64::MAX >> 16;
    }
    ((cosf as i64) << 16) / sinf as i64
}

/// Inverse of [`zoom_focal_scale_q16`]: the largest scalar whose focal ratio
/// is at least `target_focal_q16`. The focal ratio decreases monotonically as
/// the scalar widens, so a binary search over the quarter-turn range finds
/// the exact step the oracle trig table supports. Used by zoom-preset
/// selection, where magnification targets are user-facing data and the
/// scalar is the engine's storage unit.
pub fn zoom_scalar_for_focal_q16(target_focal_q16: i64) -> u32 {
    let quarter_turn = cg_mission::oracle_angle_turn_fraction(1, 4);
    if target_focal_q16 <= 0x1_0000 {
        return quarter_turn;
    }
    let mut lo = 1u32;
    let mut hi = quarter_turn;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if zoom_focal_scale_q16(mid) >= target_focal_q16 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo.saturating_sub(1).max(1)
}

#[inline]
fn imul_high32(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}

/// Terrain pitch ray-height displacement `CA = (V·sin(pitch))/cos(pitch)`
/// from `camera_ray_setup`. This is expressed directly in ray-height units,
/// not as a pixel row displacement multiplied by `S`; keeping it in ray units
/// is part of the terrain vertical focal chain.
pub fn terrain_pitch_ray_height(forward_step: i32, pitch: u32) -> i32 {
    let (pitch_sin, pitch_cos) = trig31(pitch);
    if pitch_cos == 0 {
        return 0;
    }
    ((forward_step as i64 * pitch_sin as i64) / pitch_cos as i64) as i32
}

fn object_pitch_displacement8_with_aspect(
    viewport_width: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
    pitch: u32,
    aspect_y: i32,
) -> i32 {
    let width = viewport_width.max(1) as u32;
    let zoom_scalar = zoom_scalar_from_fraction(fov_num, fov_den);
    let (fov_sin, fov_cos) = trig31(zoom_scalar >> 1);
    let (_, roll_cos) = clamped_roll_trig31(roll);
    let (pitch_sin, pitch_cos) = trig31(pitch);

    // ebx = high32_signed(2·pitch_cos·fov_sin). Doubling the full product
    // before taking high32 preserves the low-bit carry of the oracle's
    // `add eax,eax; adc edx,edx` pair.
    let den_product = pitch_cos as i64 * fov_sin as i64;
    let denominator = ((den_product * 2) >> 32) as i32;
    if denominator == 0 {
        return 0;
    }

    // low32((u32(width)·u32(AY)) >> 7), then three signed high32 stages and
    // one final full-product signed division exactly as in the byte chain.
    let aspect_y_u32 = aspect_y as u32;
    let width_aspect_scaled = (((width as u64 * aspect_y_u32 as u64) >> 7) as u32) as i32;
    let aspect_rolled = imul_high32(width_aspect_scaled, roll_cos);
    let pitch_scaled = imul_high32(aspect_rolled, pitch_sin);
    ((pitch_scaled as i64 * fov_cos as i64) / denominator as i64) as i32
}

/// Byte-decoded object pitch displacement `DAT_00429936` in oracle 8.8
/// screen rows, using the retail mode-setup display aspect correction.
/// Unlike the terrain `CA` chain, this chain passes through the viewport
/// width, vertical aspect correction, FOV cotangent, and an explicit
/// roll-cosine multiplication. The returned value already includes that
/// roll-cosine factor.
pub fn object_pitch_displacement8(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
    pitch: u32,
) -> i32 {
    object_pitch_displacement8_with_aspect(
        viewport_width,
        fov_num,
        fov_den,
        roll,
        pitch,
        oracle_mode_aspect_y(viewport_width, viewport_height),
    )
}

/// Object pitch displacement for the modern square-pixel presentation path.
/// This is identical to [`object_pitch_displacement8`] at the oracle's
/// native 4:3 modes and removes the legacy display-pixel vertical compression
/// at extended wide resolutions.
pub fn presentation_object_pitch_displacement8(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
    pitch: u32,
) -> i32 {
    object_pitch_displacement8_with_aspect(
        viewport_width,
        fov_num,
        fov_den,
        roll,
        pitch,
        aspect_y(viewport_width, viewport_height),
    )
}

/// Retail mode-setup horizontal aspect correction (`AX`) for a viewport.
/// This is the byte-decoded physical-display value used by oracle-validating
/// probes. It is unity at 4:3.
pub fn oracle_mode_aspect_x(viewport_width: i64, viewport_height: i64) -> i32 {
    ((viewport_width.max(1) * (3 << 16)) / (viewport_height.max(1) * 4)) as i32
}

/// Retail mode-setup vertical aspect correction (`AY`) for a viewport.
/// This is the byte-decoded physical-display value used by oracle-validating
/// probes. It is unity at 4:3.
pub fn oracle_mode_aspect_y(viewport_width: i64, viewport_height: i64) -> i32 {
    ((viewport_height.max(1) << 18) / (viewport_width.max(1) * 3)) as i32
}

/// Presentation horizontal aspect correction for modern square-pixel framebuffers.
/// Keeping this unity at every resolution makes horizontal and vertical focal
/// lengths match in pixel units; the retail oracle value is already unity at
/// its native 4:3 modes.
pub fn aspect_x(_viewport_width: i64, _viewport_height: i64) -> i32 {
    1 << 16
}

/// Presentation vertical aspect correction for modern square-pixel framebuffers.
/// Unity preserves object/terrain proportions at extended wide resolutions
/// instead of inheriting the original hardware mode's non-square-pixel
/// vertical compression.
pub fn aspect_y(_viewport_width: i64, _viewport_height: i64) -> i32 {
    1 << 16
}

fn projection_with_aspects_precision(
    viewport_width: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
    aspect_x: i32,
    aspect_y: i32,
    round_horizontal_tangent_quantum: bool,
) -> OracleProjection {
    let width = viewport_width.max(1);
    let zoom_scalar = zoom_scalar_from_fraction(fov_num, fov_den);
    let angle = zoom_scalar >> 1;
    let (sinf, cosf) = trig31(angle);
    let cosf = cosf.max(1);

    // tan_q17 = floor((sinf << 17) / cosf), then one truncating division by
    // viewport width. This integer floor is part of the terrain focal length.
    let tangent_q17 = ((sinf as i64) << 17) / cosf as i64;
    let horizontal_tangent_quantum = if round_horizontal_tangent_quantum {
        ((tangent_q17 + width / 2) / width) as i32
    } else {
        (tangent_q17 / width) as i32
    };

    let (roll_sin, roll_cos_raw) = clamped_roll_trig31(roll);
    let roll_cos = roll_cos_raw.max(1);

    // KX: DAT_0042994e = low32((q * wrapping(rollcos*2)) >> 24), then an
    // unsigned reciprocal division of the full 2^32 range.
    let double_roll_cos = roll_cos.wrapping_mul(2) as u32;
    let kx_denominator =
        (((horizontal_tangent_quantum as u32 as u64) * double_roll_cos as u64) >> 24) as u32;
    let kx = if kx_denominator == 0 {
        i32::MAX
    } else {
        ((1u64 << 32) / kx_denominator as u64) as i32
    };

    // KY: vertical aspect and trig cotangent chain, explicitly independent
    // of the width-floored q. Rust integer division is truncating, matching
    // x86 idiv for the positive-numerator/negative-denominator case here.
    let width_aspect_product = ((aspect_y as u64 * width as u64) >> 8) as i64;
    let vertical_partial = ((width_aspect_product * cosf as i64) >> 32) as i64;
    let vertical_product = vertical_partial * roll_cos as i64;
    let ky = (vertical_product / -(sinf as i64).max(1)) as i32;

    // rollsec = floor((0x8000<<32 + sar(rollcos,1)) / rollcos), produced by
    // the same shared helper consumed by the composite presentation chain.
    let roll_secant = oracle_rollsec16(roll);

    // aspectsec = shrd16(AX * rollsec); P = aspectsec*q. The low halves of
    // that product feed both S and the object depth scale.
    let aspect_x_u32 = aspect_x as u32;
    let aspect_step = (((aspect_x_u32 as u64) * (roll_secant as u32 as u64)) >> 16) as u32;
    let aspect_product = aspect_step as u64 * horizontal_tangent_quantum as u32 as u64;
    let aspect_product_low = aspect_product as u32;
    let step_scale = (aspect_product >> 16) as u32;
    let ray_step = (((step_scale as u64) * ORACLE_FORWARD_STEP as u64) >> 16) as u32 as i32;

    // DAT_0042995a = shrd31((P - 0xf000) * 0x555555), preserving the
    // deliberate object-near bias. Positive-frame products fit the oracle's
    // 64-bit multiply exactly.
    let biased = (aspect_product_low.wrapping_sub(61_440)) as u64;
    let object_oracle = ((biased * ((1u64 << 24) / 3)) >> 31) as u32;

    // Convert the oracle projection-dependent object scale into cg-render's
    // normalized depth space. Terrain oracle depth bits are converted by the
    // same factor (2048/S): oracle units are z*S/2^24, normalized units are
    // z/2^13.
    let object_normalized = if ray_step > 0 {
        (((object_oracle as u64) * 2048) / ray_step as u32 as u64) as u32
    } else {
        crate::voxel::DEFAULT_OBJECT_DEPTH_SCALE
    };

    OracleProjection {
        q: horizontal_tangent_quantum,
        s: ray_step,
        forward_step: ORACLE_FORWARD_STEP as i32,
        kx,
        ky,
        aspect_q_low: aspect_product_low,
        object_depth_scale_oracle: object_oracle,
        object_depth_scale_normalized: object_normalized,
        roll_sin31: roll_sin,
        roll_cos31: roll_cos,
    }
}

fn projection_with_aspects(
    viewport_width: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
    aspect_x: i32,
    aspect_y: i32,
) -> OracleProjection {
    projection_with_aspects_precision(
        viewport_width,
        fov_num,
        fov_den,
        roll,
        aspect_x,
        aspect_y,
        false,
    )
}

/// Compute the byte-decoded zoom/q/S/KX/KY/object-depth chain with the retail
/// mode-setup aspect corrections. With a nonzero denominator `fov_num/fov_den`
/// is the compatibility fractional form of the oracle zoom scalar; with
/// denominator zero a nonzero numerator is the exact scalar. Callers at the
/// default may pass either `(1, 4)` or `(0x40000000, 0)`.
pub fn oracle_projection(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> OracleProjection {
    projection_with_aspects(
        viewport_width,
        fov_num,
        fov_den,
        roll,
        oracle_mode_aspect_x(viewport_width, viewport_height),
        oracle_mode_aspect_y(viewport_width, viewport_height),
    )
}

/// Compute the same integer projection chain for the reimplementation's
/// modern square-pixel presentation. This is bit-identical to
/// [`oracle_projection`] at native 4:3 modes; at extended wide resolutions it
/// keeps vertical focal length proportional to viewport width rather than
/// compressing it to the legacy `2H/3` physical-display chain.
pub fn presentation_projection(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> OracleProjection {
    projection_with_aspects(
        viewport_width,
        fov_num,
        fov_den,
        roll,
        aspect_x(viewport_width, viewport_height),
        aspect_y(viewport_width, viewport_height),
    )
}

/// Enhanced presentation projection: the same oracle focal chain, except
/// the width-divided horizontal tangent quantum is rounded instead of
/// floor-truncated. Flooring was an inexpensive oracle approximation whose
/// error is subpixel at native resolutions but produces a visible focal
/// mismatch at modern widths. This is used only by CPU Enhanced; CPU
/// Original keeps the truncating byte chain above.
pub fn presentation_projection_enhanced(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> OracleProjection {
    projection_with_aspects_precision(
        viewport_width,
        fov_num,
        fov_den,
        roll,
        aspect_x(viewport_width, viewport_height),
        aspect_y(viewport_width, viewport_height),
        true,
    )
}

/// Convenience object-depth-scale chain for frame setup code: the value to
/// install in `PolyCamera::depth_scale` when using cg-render's normalized
/// shared depth buffer. This is projection-dependent and includes the
/// oracle's deliberate `-0xf000` near bias; do not use the legacy constant
/// for new camera setup. Like the rest of the live renderer it uses the
/// square-pixel presentation projection.
pub fn object_depth_scale_normalized(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> u32 {
    presentation_projection(viewport_width, viewport_height, fov_num, fov_den, roll)
        .object_depth_scale_normalized
}

/// CPU Enhanced counterpart of [`object_depth_scale_normalized`], using the
/// rounded horizontal tangent quantum instead of the byte-exact floor.
pub fn object_depth_scale_normalized_enhanced(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> u32 {
    presentation_projection_enhanced(viewport_width, viewport_height, fov_num, fov_den, roll)
        .object_depth_scale_normalized
}

/// Convert oracle terrain distance-accumulator depth bits into cg-render's
/// normalized shared depth space. `distance_accumulator` is the oracle edi
/// value whose bits 10..25 the terrain filler writes; the multiplication by
/// 2048/S is the exact unit relation `z*S/2^24 -> z/2^13`. Values inside the
/// old u16 span keep those numeric units unchanged. The shared lane is u32
/// so the signed ray-mip horizon can retain far ordering instead of either
/// wrapping like the oracle word lane or collapsing at 1024 cells.
/// `u32::MAX` remains the empty/sky sentinel, so saturated terrain uses
/// `MAX - 1`.
pub fn normalized_terrain_depth(distance_accumulator: i64, s: i32) -> u32 {
    if distance_accumulator <= 0 || s <= 0 {
        return 0;
    }
    let oracle_depth = (distance_accumulator >> 10) as u128;
    let normalized = (oracle_depth * 2048) / (s as u32 as u128);
    normalized.min((u32::MAX - 1) as u128) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enhanced_projection_rounds_only_the_width_tangent_quantum() {
        let oracle = presentation_projection(1900, 1200, 1, 4, 0);
        let enhanced = presentation_projection_enhanced(1900, 1200, 1, 4, 0);
        assert_eq!(oracle.q, 68);
        assert_eq!(enhanced.q, 69);
        assert_eq!(oracle.roll_cos31, enhanced.roll_cos31);
        assert_eq!(oracle.roll_sin31, enhanced.roll_sin31);

        // At oracle-class widths the rounded result often differs by only
        // one quantum; CPU Enhanced is a presentation mode, not a byte-exact
        // oracle mode, but the geometric correction remains subpixel-scale
        // there while becoming significant at modern widths.
        let oracle_320 = presentation_projection(320, 200, 1, 4, 0);
        let enhanced_320 = presentation_projection_enhanced(320, 200, 1, 4, 0);
        assert_eq!(oracle_320.q, 409);
        assert_eq!(enhanced_320.q, 410);
    }

    #[test]
    fn default_width640_chain_matches_captured_oracle_values() {
        let projection = oracle_projection(640, 480, 1, 4, 0);
        assert_eq!(projection.q, 0xcc);
        assert_eq!(projection.s, 0x198);
        assert_eq!(projection.kx, 0x14142);
        assert_eq!(projection.ky, -81919);
        assert_eq!(projection.aspect_q_low, 0xcc0000);
        assert_eq!(projection.object_depth_scale_oracle, 0x875f);
        // The oracle deliberately keeps two different vertical focal chains:
        // polygon |KY|/256 and terrain V/S. At 640×480/default zoom these are
        // 319.996… and 321.254… px respectively in 16.16 fixed point.
        assert_eq!(projection.object_vertical_focal_q16(), 0x13f_ff00);
        assert_eq!(projection.terrain_vertical_focal_q16(), 0x141_4141);
    }

    #[test]
    fn presentation_projection_matches_oracle_at_native_4x3() {
        for (width, height) in [(320, 240), (640, 480), (1280, 960)] {
            for roll in [0, 0x1000_0000] {
                let oracle = oracle_projection(width, height, 1, 4, roll);
                let presentation = presentation_projection(width, height, 1, 4, roll);
                assert_eq!(
                    (
                        presentation.q,
                        presentation.s,
                        presentation.kx,
                        presentation.ky,
                        presentation.aspect_q_low,
                        presentation.object_depth_scale_oracle,
                        presentation.object_depth_scale_normalized,
                    ),
                    (
                        oracle.q,
                        oracle.s,
                        oracle.kx,
                        oracle.ky,
                        oracle.aspect_q_low,
                        oracle.object_depth_scale_oracle,
                        oracle.object_depth_scale_normalized,
                    ),
                    "{width}x{height} roll {roll:#x}",
                );
            }
        }
    }

    #[test]
    fn presentation_projection_removes_legacy_vertical_compression() {
        let oracle = oracle_projection(320, 200, 1, 4, 0);
        let presentation = presentation_projection(320, 200, 1, 4, 0);
        assert_eq!(oracle.ky, -34132);
        assert_eq!(presentation.ky, -40959);
        assert_eq!(aspect_x(320, 200), 0x1_0000);
        assert_eq!(aspect_y(320, 200), 0x1_0000);
        assert_ne!(oracle_mode_aspect_x(320, 200), 0x1_0000);
        assert_ne!(oracle_mode_aspect_y(320, 200), 0x1_0000);

        let oracle_ratio = oracle.ky.unsigned_abs() as f64 / oracle.kx as f64;
        let presentation_ratio = presentation.ky.unsigned_abs() as f64 / presentation.kx as f64;
        assert!(oracle_ratio < 0.84, "oracle ratio {oracle_ratio}");
        assert!(presentation_ratio > 0.99, "presentation ratio {presentation_ratio}");
    }

    #[test]
    fn presentation_object_pitch_matches_oracle_only_at_native_4x3() {
        let pitch = 0x1000_0000;
        assert_eq!(
            object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, pitch),
            presentation_object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, pitch),
        );
        let oracle = object_pitch_displacement8(320, 200, 0x4000_0000, 0, 0, pitch).abs();
        let presentation =
            presentation_object_pitch_displacement8(320, 200, 0x4000_0000, 0, 0, pitch).abs();
        assert!(
            presentation > oracle,
            "wide presentation pitch displacement {presentation} must exceed compressed oracle value {oracle}",
        );
    }

    #[test]
    fn exact_zoom_scalar_interface_uses_cotangent() {
        assert_eq!(zoom_scalar_from_fraction(0, 0), 0x4000_0000);
        assert_eq!(zoom_scalar_from_fraction(0x1c71_c700, 0), 0x1c71_c700);
        assert_eq!(zoom_focal_scale_q16(0x4000_0000), 0x1_0000);
        // Zoom minimum 0x2aaaaa80 has a 30° half-angle; the oracle focal
        // ratio is cot(30°)=√3, not the linear reciprocal scalar ratio 1.5.
        let zmin_scale = zoom_focal_scale_q16(0x2aaa_aa80);
        let expected = (1.7320508075688772f64 * 65536.0) as i64;
        assert!((zmin_scale - expected).abs() <= 2, "zmin={zmin_scale} expect≈{expected}");
    }

    #[test]
    fn pitch_chains_use_independent_object_and_terrain_quantums() {
        // Controlled oracle captures at ±22.5°: CA=±0xd413 and object
        // DAT_00429936=+0x848b / 0xffff7b74 at width 640/default zoom.
        assert_eq!(terrain_pitch_ray_height(0x2_0000, 0x1000_0000), 0xd413);
        assert_eq!(terrain_pitch_ray_height(0x2_0000, 0xf000_0000), -0xd413);
        assert_eq!(
            object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, 0x1000_0000),
            0x848b,
        );
        assert_eq!(
            object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, 0xf000_0000),
            0xffff7b74u32 as i32,
        );
        let pitch_ten_degrees = 0x071c_71c7;
        assert_eq!(terrain_pitch_ray_height(0x2_0000, pitch_ten_degrees), 23111);
        assert_eq!(
            object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, pitch_ten_degrees),
            // The oracle's interpolated 512-entry trig table loses one 8.8
            // row unit relative to exact mathematical sine at 10°.
            14443,
        );
        // The replay contact probe's frame-20 pitch is slightly negative.
        // These signs matter: object displacement is in 8.8 screen rows,
        // while terrain CA is already in ray-height units.
        let replay_pitch = 0xff8d_6dd0;
        assert_eq!(terrain_pitch_ray_height(0x2_0000, replay_pitch), -1439);
        assert_eq!(
            object_pitch_displacement8(640, 480, 0x4000_0000, 0, 0, replay_pitch),
            -900,
        );
    }

    #[test]
    fn normalized_terrain_depth_preserves_legacy_units_and_uses_u32_range() {
        assert_eq!(normalized_terrain_depth(64 << 10, 2048), 64);
        assert_eq!(normalized_terrain_depth(70_000 << 10, 2048), 70_000);
        assert_eq!(normalized_terrain_depth((u32::MAX as i64) << 10, 2048), u32::MAX - 1);
    }

    #[test]
    fn roll_width640_chain_matches_controlled_captures() {
        // AX/AY are mode-setup aspect corrections (4:3 at 640×480), not
        // cockpit-window clipping ratios; the controlled 370-row viewport
        // captures therefore still use the 640×480 aspect chain.
        let projection = oracle_projection(640, 480, 1, 4, 0x1000_0000);
        assert_eq!(projection.s, 0x1b8);
        assert_eq!(projection.kx, 0x15bba);
        assert_eq!(projection.ky, -75683, "0xffffd85d");
        let projection_45deg = oracle_projection(640, 480, 1, 4, 0x2000_0000);
        assert_eq!(projection_45deg.s, 0x240);
        assert_eq!(projection_45deg.kx, 0x1c655);
        assert_eq!(projection_45deg.ky, -57926, "0xffff1dba");
    }
}
