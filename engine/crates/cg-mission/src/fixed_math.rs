//! Deterministic fixed-point math shared by mission data, simulation, and
//! rendering.
//!
//! Oracle anchors: sine table `DAT_004531b0`, interpolated trig helper
//! `0045316a`, rotation helpers `004258d5`/`00425993`, and attachment
//! scaling `00425744`. The functions preserve the oracle's exact wrapping
//! and truncation behavior; callers use semantic names rather than raw
//! shifts or x86 operation names.

/// Oracle transform-stack entry. Angles are wrapping full-circle `u32`
/// units; the multiplication order is pitch/roll/yaw as stored in the
/// oracle's three parallel stack arrays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TransformEntry {
    pub pitch: u32,
    pub roll: u32,
    pub yaw: u32,
}

/// Object-position units per foot. Terrain cells are nominally six feet
/// wide; the oracle's conversion quantum is the integer byte-stream value
/// below rather than an exact power-of-two fraction.
pub const POSITION_UNITS_PER_FOOT: i64 = 87_381;

/// Angular units per degree in the oracle's full-circle `u32` convention.
/// The byte streams build most whole-degree constants by multiplying this
/// truncated one-degree quantum, rather than by rounding each target angle
/// independently from the full circle.
pub const ANGLE_UNITS_PER_DEGREE: u32 = ((1u64 << 32) / 360) as u32;

/// Whole-degree angle in oracle full-circle units, using the oracle's
/// per-degree quantum multiplication exactly.
pub const fn oracle_angle_degrees(degrees: u32) -> u32 {
    degrees * ANGLE_UNITS_PER_DEGREE
}

/// Signed view of [`oracle_angle_degrees`] for steering and clamp lanes.
pub const fn oracle_angle_degrees_signed(degrees: u32) -> i32 {
    oracle_angle_degrees(degrees) as i32
}

/// Fractional-degree angle constructed as the oracle degree quantum times
/// `numerator / denominator`, with integer truncation after multiplication.
pub const fn oracle_angle_degree_fraction(numerator: u32, denominator: u32) -> u32 {
    ((ANGLE_UNITS_PER_DEGREE as u64 * numerator as u64) / denominator as u64) as u32
}

/// Signed view of [`oracle_angle_degree_fraction`].
pub const fn oracle_angle_degree_fraction_signed(numerator: u32, denominator: u32) -> i32 {
    oracle_angle_degree_fraction(numerator, denominator) as i32
}

/// Fraction of a full turn in oracle angular units. This form is for the
/// byte streams whose angles are exact binary turn fractions rather than
/// multiples of the truncated degree quantum.
pub const fn oracle_angle_turn_fraction(numerator: u64, denominator: u64) -> u32 {
    (((1u64 << 32) * numerator) / denominator) as u32
}

/// Distance in oracle object-position units.
pub const fn position_units_for_feet(feet: i64) -> i64 {
    feet * POSITION_UNITS_PER_FOOT
}

/// Cosine value produced by the oracle trig table for a zero angle. The
/// rotation helpers skip a plane only on this exact identity value.
pub const IDENTITY_COSINE: i32 = i32::MAX;

/// Signed high word of `a * b`. This is the raw `imul` high-dword form used
/// by several oracle impulse and torque paths.
#[inline]
pub fn signed_high_product(lhs: i32, rhs: i32) -> i32 {
    ((lhs as i64 * rhs as i64) >> 32) as i32
}

/// Unsigned high word of the 32-bit products, returned as a signed dword.
#[inline]
pub fn unsigned_high_product(lhs: i32, rhs: i32) -> i32 {
    (((lhs as u32 as u64) * (rhs as u32 as u64)) >> 32) as u32 as i32
}

/// Oracle sine-table multiply: high word of the signed product, then doubled.
/// Used by force and flight paths that consume the amplitude-2^31 sine table.
#[inline]
pub fn sine_table_product(lhs: i32, rhs: i32) -> i32 {
    (((lhs as i64 * rhs as i64) >> 32) * 2) as i32
}

/// Oracle rotation multiply: the first operand is doubled with i32 wraparound
/// before the signed 64-bit product's high word is kept. The wraparound is
/// observable and must not be replaced by `sine_table_product`.
#[inline]
pub fn rotation_product(lhs: i32, rhs: i32) -> i32 {
    ((lhs.wrapping_mul(2) as i64 * rhs as i64) >> 32) as i32
}

/// Canonical signed-dword bit pattern in the host's widened `i64`
/// representation. This is a no-op for values already in range and exactly
/// reproduces the oracle's dword store for values that crossed either signed
/// boundary.
#[inline]
pub fn signed_dword(value: i64) -> i64 {
    value as i32 as i64
}

/// Signed-dword wrapping addition for oracle object-position lanes.
#[inline]
pub fn signed_dword_add(left: i64, right: i64) -> i64 {
    signed_dword(left.wrapping_add(right))
}

fn sin512_table() -> &'static [i32; 640] {
    static TABLE: std::sync::OnceLock<[i32; 640]> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        // π in unsigned Q48 fixed point, truncated after the first twelve
        // fractional hex digits (the next digit is zero). Integer-only
        // Taylor evaluation avoids host transcendental functions while still
        // reproducing the oracle table's mathematically rounded entries.
        const PI_Q48: i128 = (3i128 << 48) + 39_854_788_871_587i128;
        fn mul_q48(lhs: i128, rhs: i128) -> i128 {
            (lhs * rhs) >> 48
        }
        fn sine_q48(angle: i128) -> i128 {
            let angle_squared = mul_q48(angle, angle);
            let mut term = angle;
            let mut sum = angle;
            // Magnitude recurrence for x^(2n+1)/(2n+1)!, alternating signs
            // in the sum. Through x^25 the truncation error is far below one
            // output LSB even at the π/2 reduction boundary.
            for term_index in 1i128..=12 {
                term = mul_q48(term, angle_squared) / ((2 * term_index) * (2 * term_index + 1));
                if term_index & 1 == 1 {
                    sum -= term;
                } else {
                    sum += term;
                }
            }
            sum
        }

        let mut entries = [0i32; 640];
        for (entry_index, entry) in entries.iter_mut().enumerate() {
            let index = entry_index % 512;
            let is_negative = index >= 256;
            let half_index = index % 256;
            let mirror = half_index.min(256 - half_index) as i128;
            let rounded = if mirror == 0 {
                0i128
            } else if mirror == 128 {
                // Exact quadrantal sine before the oracle amplitude clamps.
                1i128 << 31
            } else {
                let angle = PI_Q48 * mirror / 256;
                let sine = sine_q48(angle);
                // Q48 → amplitude 2^31, rounded to nearest.
                (sine + (1i128 << 16)) >> 17
            };
            // Oracle amplitude clamp is asymmetric at the negative peak:
            // entry 128 is +0x7fffffff while entry 384 is -0x7ffffffe.
            let ideal = if is_negative {
                (-rounded).max(-(i32::MAX as i128 - 1)) as i32
            } else {
                rounded.min(i32::MAX as i128) as i32
            };
            // Nine remaining entries carry one-LSB generation noise in the
            // oracle table. Pin those byte-extracted values rather than
            // ideal mathematical rounding; deterministic consumers depend on
            // the exact bit patterns.
            *entry = match index {
                227 => 748223419,
                238 => 470516331,
                251 => 131685279,
                310 => -1321199780,
                465 => -1171076496,
                479 => -846091464,
                483 => -748223419,
                494 => -470516331,
                507 => -131685279,
                _ => ideal,
            };
        }
        entries
    })
}

/// Non-interpolated oracle 512-entry sine-table access. The cosine view is
/// simply index+128; indices wrap at the 512-entry angular period rather than
/// at the 640-entry padded backing table.
pub fn sin512_entry(index: usize) -> i32 {
    sin512_table()[index % 512]
}

/// Interpolating oracle trig lookup. Returns `(cos, sin)` in amplitude
/// approximately 2^31, implementing the exact doubled-product subtraction
/// described in the attachment spec.
pub fn trig_pair(angle: u32) -> (i32, i32) {
    let sector_index = (angle >> 23) as usize;
    let fraction = (angle & ((1 << 23) - 1)) << 8;
    let lerp_delta = |first: i32, second: i32| -> i32 {
        let product = (first as i64 - second as i64) * (fraction as i64);
        (((product as u64) << 1) >> 32) as u32 as i32
    };
    let sin0 = sin512_entry(sector_index);
    let sin1 = sin512_entry(sector_index + 1);
    let sin = sin0.wrapping_sub(lerp_delta(sin0, sin1));
    // The cosine lookahead index wraps at the 512-entry angular period:
    // for angles in the final sector (i near 511) the interpolation partner
    // of cos = sin(i + 128) is sin((i + 129) mod 512).
    let cos0 = sin512_entry(sector_index + 128);
    let cos1 = sin512_entry(sector_index + 129);
    let cos = cos0.wrapping_sub(lerp_delta(cos0, cos1));
    (cos, sin)
}

/// Exact signed 16.16 scale extraction used on attachment components:
/// low 32 bits of the logical `(product >> 16)` bit pattern (SHRD result).
pub fn scale_attachment_component(component: i32, scale: i32) -> i32 {
    let prod = component as i64 * scale as i64;
    (((prod as u64) >> 16) as u32) as i32
}

/// Trig values for one roll/pitch/yaw attitude in the oracle `(x,z,y)`
/// vector convention. Fields are `(cos, sin)` pairs.
#[derive(Debug, Clone, Copy)]
pub struct RotationTrig {
    pub roll_cos: i32,
    pub roll_sin: i32,
    pub pitch_cos: i32,
    pub pitch_sin: i32,
    pub yaw_cos: i32,
    pub yaw_sin: i32,
}

impl RotationTrig {
    /// Interpolated trig lookup shared by the oracle rotation helpers.
    pub fn interpolated(roll: u32, pitch: u32, yaw: u32) -> Self {
        let (roll_cos, roll_sin) = trig_pair(roll);
        let (pitch_cos, pitch_sin) = trig_pair(pitch);
        let (yaw_cos, yaw_sin) = trig_pair(yaw);
        Self { roll_cos, roll_sin, pitch_cos, pitch_sin, yaw_cos, yaw_sin }
    }

    /// Trig values for a transform-stack entry.
    pub fn for_entry(entry: TransformEntry) -> Self {
        Self::interpolated(entry.roll, entry.pitch, entry.yaw)
    }
}

/// Forward oracle rotation `004258d5`: roll, then pitch, then yaw, in the
/// oracle vector order `(x, longitudinal-z, vertical-y)`.
pub fn forward_rotate_vector(vector: [i32; 3], trig: RotationTrig) -> [i32; 3] {
    let (mut x, mut z, mut y) = (vector[0], vector[1], vector[2]);

    if trig.roll_cos != IDENTITY_COSINE {
        let x_after_roll = rotation_product(x, trig.roll_cos).wrapping_sub(rotation_product(y, trig.roll_sin));
        let y_after_roll = rotation_product(y, trig.roll_cos).wrapping_add(rotation_product(x, trig.roll_sin));
        x = x_after_roll;
        y = y_after_roll;
    }
    if trig.pitch_cos != IDENTITY_COSINE {
        let z_after_pitch = rotation_product(z, trig.pitch_cos).wrapping_add(rotation_product(y, trig.pitch_sin));
        let y_after_pitch = rotation_product(y, trig.pitch_cos).wrapping_sub(rotation_product(z, trig.pitch_sin));
        z = z_after_pitch;
        y = y_after_pitch;
    }
    if trig.yaw_cos != IDENTITY_COSINE {
        let x_after_yaw = rotation_product(x, trig.yaw_cos).wrapping_add(rotation_product(z, trig.yaw_sin));
        let z_after_yaw = rotation_product(z, trig.yaw_cos).wrapping_sub(rotation_product(x, trig.yaw_sin));
        x = x_after_yaw;
        z = z_after_yaw;
    }
    [x, z, y]
}

/// Inverse/transpose oracle rotation `00425993`: inverse yaw, inverse pitch,
/// inverse roll. One call consumes one attitude entry.
pub fn inverse_rotate_vector(vector: [i32; 3], trig: RotationTrig) -> [i32; 3] {
    let (mut x, mut z, mut y) = (vector[0], vector[1], vector[2]);

    if trig.yaw_cos != IDENTITY_COSINE {
        let x_after_yaw = rotation_product(x, trig.yaw_cos).wrapping_sub(rotation_product(z, trig.yaw_sin));
        let z_after_yaw = rotation_product(z, trig.yaw_cos).wrapping_add(rotation_product(x, trig.yaw_sin));
        x = x_after_yaw;
        z = z_after_yaw;
    }
    if trig.pitch_cos != IDENTITY_COSINE {
        let z_after_pitch = rotation_product(z, trig.pitch_cos).wrapping_sub(rotation_product(y, trig.pitch_sin));
        let y_after_pitch = rotation_product(y, trig.pitch_cos).wrapping_add(rotation_product(z, trig.pitch_sin));
        z = z_after_pitch;
        y = y_after_pitch;
    }
    if trig.roll_cos != IDENTITY_COSINE {
        let x_after_roll = rotation_product(x, trig.roll_cos).wrapping_add(rotation_product(y, trig.roll_sin));
        let y_after_roll = rotation_product(y, trig.roll_cos).wrapping_sub(rotation_product(x, trig.roll_sin));
        x = x_after_roll;
        y = y_after_roll;
    }
    [x, z, y]
}

/// Rotate one `(x,z,y)` vector through roll, then pitch, then yaw using
/// the byte-exact sign structure of oracle helper 004258d5.
pub fn rotate_roll_pitch_yaw(x: i32, z: i32, y: i32, entry: TransformEntry) -> (i32, i32, i32) {
    let rotated = forward_rotate_vector([x, z, y], RotationTrig::for_entry(entry));
    (rotated[0], rotated[1], rotated[2])
}

/// Rotate `(x,z,y)` through entries deepest-child first down to entry 0.
/// `depth` is the oracle active entry count: entries `0..depth` apply.
pub fn rotate_transform_stack(
    x: i32,
    z: i32,
    y: i32,
    entries: &[TransformEntry],
    depth: usize,
) -> (i32, i32, i32) {
    let mut result = (x, z, y);
    for entry in entries.iter().take(depth).skip(1).rev().chain(entries.first()) {
        result = rotate_roll_pitch_yaw(result.0, result.1, result.2, *entry);
    }
    result
}

/// Scale and rotate one attachment displacement exactly as helper
/// 00425744 does, returning the oracle's `(x,z,y)` displacement ordering.
pub fn attachment_displacement(
    attachment: [i32; 3],
    uniform_scale: i32,
    entries: &[TransformEntry],
    depth: usize,
) -> (i32, i32, i32) {
    let scaled_x = scale_attachment_component(attachment[0], uniform_scale);
    let scaled_z = scale_attachment_component(attachment[1], uniform_scale);
    let scaled_y = scale_attachment_component(attachment[2], uniform_scale);
    rotate_transform_stack(scaled_x, scaled_z, scaled_y, entries, depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_table_matches_oracle_bytes_at_representative_entries() {
        // Bytes at 004531b0: entries 1..3 are 01921d20, 03242abf,
        // 04b6195d. The amplitude clamp is asymmetric at the negative peak:
        // entry 128 is +0x7fffffff while entry 384 is -0x7ffffffe.
        assert_eq!(sin512_entry(0), 0);
        assert_eq!(sin512_entry(1), 0x0192_1d20);
        assert_eq!(sin512_entry(2), 0x0324_2abf);
        assert_eq!(sin512_entry(3), 0x04b6_195d);
        assert_eq!(sin512_entry(128), 0x7fff_ffff);
        assert_eq!(sin512_entry(256), 0);
        assert_eq!(sin512_entry(384), -0x7fff_fffe);
        for (index, value) in [
            (227, 748223419),
            (238, 470516331),
            (251, 131685279),
            (310, -1321199780),
            (465, -1171076496),
            (479, -846091464),
            (483, -748223419),
            (494, -470516331),
            (507, -131685279),
        ] {
            assert_eq!(sin512_entry(index), value, "index {index}");
        }
    }

    #[test]
    fn attachment_scale_uses_exact_shrd_bit_extraction() {
        assert_eq!(scale_attachment_component(0x1_0000, 0x15555), 0x15555);
        assert_eq!(scale_attachment_component(-1, 0x15555), -2);
        assert_eq!(scale_attachment_component(-0x1_0000, 0x15555), -0x15555);
    }

    #[test]
    fn identity_rotation_preserves_xzy_vector() {
        let vector = (0x1_0000, -0x2000, 0x3000);
        assert_eq!(rotate_roll_pitch_yaw(vector.0, vector.1, vector.2, TransformEntry::default()), vector);
    }

    #[test]
    fn quarter_turn_yaw_matches_byte_decoded_sign_structure() {
        let result = rotate_roll_pitch_yaw(
            0x1_0000,
            0,
            0,
            TransformEntry { pitch: 0, roll: 0, yaw: 0x4000_0000 },
        );
        assert!(result.0.abs() <= 2, "x residual: {result:?}");
        assert!((result.1 + 0xffff).abs() <= 2, "z quarter-turn: {result:?}");
        assert_eq!(result.2, 0);
    }

    #[test]
    fn trig_lookup_wraps_at_angular_period_without_table_overrun() {
        for angle in [0xff00_0000, 0xffff_0000, u32::MAX] {
            let _ = trig_pair(angle);
        }
        assert_eq!(sin512_entry(512), sin512_entry(0));
        assert_eq!(sin512_entry(1029), sin512_entry(5));
    }

    #[test]
    fn transform_stack_composes_child_inside_object_attitude() {
        let entries = [
            TransformEntry { pitch: 0, roll: 0, yaw: 0x4000_0000 },
            TransformEntry { pitch: 0, roll: 0, yaw: 0x4000_0000 },
        ];
        let result = rotate_transform_stack(0x1_0000, 0, 0, &entries, 2);
        assert!((result.0 + 0xffff).abs() <= 3, "two quarter turns reverse x: {result:?}");
        assert!(result.1.abs() <= 3, "z residual: {result:?}");
    }

    #[test]
    fn transform_stack_applies_leaf_pitch_before_root_yaw() {
        // Distinct planes are non-commutative. A forward z vector under the
        // child quarter-pitch becomes vertical before the root quarter-yaw;
        // yaw then leaves it vertical. Reversing that order would first move
        // z into x and leave a large horizontal residual.
        let entries = [
            TransformEntry { pitch: 0, roll: 0, yaw: 0x4000_0000 },
            TransformEntry { pitch: 0x4000_0000, roll: 0, yaw: 0 },
        ];
        let result = rotate_transform_stack(0, 0x1_0000, 0, &entries, 2);
        assert!(result.0.abs() <= 3, "x residual: {result:?}");
        assert!(result.1.abs() <= 3, "z residual: {result:?}");
        assert!((result.2 + 0xffff).abs() <= 3, "vertical result: {result:?}");
    }

    #[test]
    fn attachment_helper_scales_then_rotates() {
        let entries = [TransformEntry { pitch: 0, roll: 0, yaw: 0x4000_0000 }];
        // One 16.16 foot at the unit world scale is exactly 0x15555 world
        // units before rotation; quarter yaw moves x into negative z.
        let result = attachment_displacement([0x1_0000, 0, 0], 0x15555, &entries, 1);
        assert!(result.0.abs() <= 2, "x residual: {result:?}");
        assert!((result.1 + 0x15554).abs() <= 3, "z displacement: {result:?}");
        assert_eq!(result.2, 0);
    }

    #[test]
    fn sine_table_matches_oracle_extraction_checksum() {
        let mut hash = 0xcbf29ce484222325u64;
        for entry_index in 0..512 {
            for byte in sin512_entry(entry_index).to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        }
        assert_eq!(hash, 0x0e18e796bdcb9216);
    }

    #[test]
    fn signed_dword_helpers_match_oracle_dword_lanes() {
        assert_eq!(signed_dword(i64::from(i32::MAX) + 1), i64::from(i32::MIN));
        assert_eq!(signed_dword(-1), -1);
        assert_eq!(signed_dword_add(i64::from(i32::MAX), 1), i64::from(i32::MIN));
        assert_eq!(signed_dword_add(i64::from(i32::MIN), -1), i64::from(i32::MAX));
    }
}
