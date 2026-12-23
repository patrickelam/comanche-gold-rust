//! Platform-deterministic fixed-point trigonometry shared by simulation and
//! rendering.
//!
//! These functions use integer CORDIC only. They deliberately do not use host
//! floating-point transcendental functions, whose results are not guaranteed
//! to be bit-identical across platforms and math libraries.

/// Fixed-point sine, angle full-circle = 2^32, output 2.30 fixed.
pub fn sin32(angle: u32) -> i64 {
    cordic(angle).0
}

/// Fixed-point cosine, angle full-circle = 2^32, output 2.30 fixed.
pub fn cos32(angle: u32) -> i64 {
    cordic(angle).1
}

/// CORDIC rotation-mode sine/cosine in 2.30 fixed point.
/// Angle full circle = 2^32. Returns (sin, cos).
fn cordic(angle: u32) -> (i64, i64) {
    // atan(2^-i) in units of full-circle/2^32, for i in 0..30 - integer
    // constants, computed once offline in exact arithmetic.
    const ATAN: [u32; 30] = [
        536870912, 316933405, 167458907, 85004756, 42667331, 21354465, 10679838,
        5340245, 2670163, 1335086, 667544, 333772, 166886, 83443,
        41721, 20860, 10430, 5215, 2607, 1303, 651,
        325, 162, 81, 40, 20, 10, 5,
        2, 1,
    ];
    // CORDIC gain compensation K(30) ≈ 0.607252935 in 2.30 fixed
    const K: i64 = 652032874; // 0.607252935 * 2^30, correctly rounded

    // Fold angle into [-quarter, +quarter] of circle using symmetry.
    let quadrant = angle >> 30;
    let mut reduced_angle = angle & ((1 << 30) - 1); // within quarter-circle positive domain
                                                  // mirror second half of each quadrant for range reduction to [0,45°]
    let mut mirrored = false;
    if reduced_angle > 1 << 29 {
        reduced_angle = (1 << 30) - reduced_angle;
        mirrored = true;
    }

    // CORDIC state: scaled cosine/sine accumulators and the residual angle.
    let mut cos_scaled: i64 = K;
    let mut sin_scaled: i64 = 0;
    let mut angle_residual: i64 = reduced_angle as i64;
    for iteration in 0..30 {
        let direction = if angle_residual >= 0 { 1i64 } else { -1i64 };
        let next_cos = cos_scaled - direction * (sin_scaled >> iteration);
        let next_sin = sin_scaled + direction * (cos_scaled >> iteration);
        angle_residual -= direction * ATAN[iteration] as i64;
        cos_scaled = next_cos;
        sin_scaled = next_sin;
    }
    // cos_scaled/sin_scaled hold cos/sin of the reduced angle in 2.30. Rebuild
    // the true angle: the mirror folds r>45° via sin(r)=cos(90°−r),
    // cos(r)=sin(90°−r); quadrants then rotate by whole right angles -
    // q1/q3 swap sin/cos.
    let mut sin = sin_scaled;
    let mut cos = cos_scaled;
    if mirrored {
        std::mem::swap(&mut sin, &mut cos);
    }
    match quadrant {
        0 => (sin, cos),
        1 => (cos, -sin),  // a = 90°+r: sin=cos(r), cos=−sin(r)
        2 => (-sin, -cos), // a = 180°+r
        _ => (-cos, sin),  // a = 270°+r: sin=−cos(r), cos=sin(r)
    }
}
