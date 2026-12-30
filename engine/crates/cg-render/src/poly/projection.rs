use super::PolyCamera;

/// Presentation-projection coefficients for a viewport of `width`×`height`
/// output pixels at zero roll: `(kx, ky)` per the validated oracle integer
/// algebra. `KX ≈ 128·W`; in the live square-pixel presentation `KY` follows
/// the same width-derived focal scale rather than the retail legacy
/// physical-display `2H/3` compression. At native 4:3 modes the two chains
/// are identical. When rendering into an overscanned roll source frame that
/// is cropped rather than rescaled, pass the OUTPUT viewport size: source
/// and output share pixel scale.
pub fn projection_coefficients(viewport_width: i64, viewport_height: i64) -> (i64, i64) {
    projection_coefficients_zoom(viewport_width, viewport_height, 1, 4)
}

/// Zoom-aware form of [`projection_coefficients`]. The fractional arguments
/// represent the oracle angular zoom scalar itself (default `(1,4)`), not a
/// linear focal-length ratio.
pub fn projection_coefficients_zoom(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
) -> (i64, i64) {
    let projection = crate::camera::presentation_projection(viewport_width, viewport_height, fov_num, fov_den, 0);
    (projection.kx as i64, projection.ky as i64)
}

/// Roll-scaled oracle projection coefficients plus the byte-decoded shear
/// coefficients. KX magnifies as `sec(roll)` and KY compresses as
/// `cos(roll)` before the projection-site shear pair. Returning them as one
/// frame-setup tuple prevents the historically easy mistake of applying the
/// shear without the reciprocal focal scaling (or vice versa).
pub fn rolled_projection_coefficients(
    viewport_width: i64,
    viewport_height: i64,
    roll: u32,
) -> (i64, i64, i32, i32) {
    rolled_projection_coefficients_zoom(viewport_width, viewport_height, 1, 4, roll)
}

/// Zoom-aware rolled oracle projection coefficients. Keeping the angular
/// zoom scalar inside the same q/KX/KY chain is required for coherent zoom:
/// focal length is cotangent of half the scalar, never linear inverse zoom.
pub fn rolled_projection_coefficients_zoom(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> (i64, i64, i32, i32) {
    let projection = crate::camera::presentation_projection(viewport_width, viewport_height, fov_num, fov_den, roll);
    let (shear_a, shear_b) = roll_shear_coefficients(viewport_width, viewport_height, roll);
    (
        projection.kx as i64,
        projection.ky as i64,
        shear_a,
        shear_b,
    )
}

/// CPU Enhanced counterpart of [`rolled_projection_coefficients_zoom`].
/// The projection focal chain uses the rounded horizontal tangent quantum;
/// the roll shear pair remains the byte-decoded projection-site pair for
/// callers that need direct-roll object rendering. The enhanced mission
/// compositor ordinarily passes zero roll here and applies
/// [`high_precision_roll_composite_transform`] to the completed world.
pub fn rolled_projection_coefficients_zoom_enhanced(
    viewport_width: i64,
    viewport_height: i64,
    fov_num: u32,
    fov_den: u32,
    roll: u32,
) -> (i64, i64, i32, i32) {
    let projection = crate::camera::presentation_projection_enhanced(viewport_width, viewport_height, fov_num, fov_den, roll);
    let (shear_a, shear_b) = roll_shear_coefficients(viewport_width, viewport_height, roll);
    (
        projection.kx as i64,
        projection.ky as i64,
        shear_a,
        shear_b,
    )
}

#[inline]
fn imul_pair_i32(first: i32, second: i32) -> (i32, i32) {
    let product = first as i64 * second as i64;
    (product as i32, (product >> 32) as i32)
}

/// SHRD eax,edx,N after a 32×32→64 multiply: low 32 bits of the logical
/// right-shifted edx:eax bit pair. The oracle uses this bit-level operation
/// for both positive and negative fixed-point products.
#[inline]
pub(super) fn shrd_pair_i32(low: i32, high: i32, shift_count: u32) -> i32 {
    let bit_pair = ((high as u32 as u64) << 32) | low as u32 as u64;
    ((bit_pair >> (shift_count & 31)) as u32) as i32
}

/// 32-bit x86 shift semantics: the count is masked to five bits before the
/// shift. This matters at table/log2 edge cases such as a zero-bit texture
/// dimension, where `32 - log2` becomes zero after masking rather than
/// shifting the operand away entirely.
#[inline]
pub(super) fn x86_shl32(value: u32, count: u32) -> u32 {
    value << (count & 31)
}

#[inline]
pub(super) fn x86_shr32(value: u32, count: u32) -> u32 {
    value >> (count & 31)
}

#[inline]
fn add_pair_i32(low: i32, high: i32, addend: u32) -> (i32, i32) {
    let bit_pair =
        (((high as u32 as u64) << 32) | low as u32 as u64).wrapping_add(addend as u64);
    ((bit_pair as u32) as i32, ((bit_pair >> 32) as u32) as i32)
}

#[inline]
fn imul_high_i32(first: i32, second: i32) -> i32 {
    ((first as i64 * second as i64) >> 32) as i32
}

/// Oracle-compatible signed sine/cosine amplitude 0x7fffffff lives in
/// `crate::camera`; all roll/projection consumers share that one snapshot.
/// Roll sine/cosine in 2.30 after the byte-decoded DAT_0041be50 clamp.
/// The values are the same oracle amplitude-0x7fffffff snapshot consumed by
/// the shear and focal chains, shifted down one bit for the composite matrix;
/// they are not an independently rounded CORDIC sample.
fn roll_sin_cos30(roll: u32) -> (i64, i64) {
    let (sin31, cos31) = crate::camera::clamped_roll_trig31(roll);
    // Convert amplitude 0x7fffffff to 2.30 with nearest-bit rounding so the
    // oracle's exact cardinal `0x7fffffff` cosine remains the exact 2.30 one.
    (((sin31 as i64 + 1) >> 1), ((cos31 as i64 + 1) >> 1))
}

/// Roll cosine in 2.30 after the byte-decoded DAT_0041be50 clamp. This is
/// the vertical scale factor carried inside oracle DAT_00429936 (the pitch
/// horizon displacement) as well as KY; exposing the same snapshot keeps
/// terrain, polygon, and effect projection frame-coherent.
pub fn roll_cos30(roll: u32) -> i64 {
    roll_sin_cos30(roll).1
}

fn roll_shear_coefficients_with_aspects(
    roll: u32,
    aspect_x: i32,
    aspect_y: i32,
) -> (i32, i32) {
    let (roll_sin, roll_cos) = crate::camera::clamped_roll_trig31(roll);

    // roll_sec = floor((0x8000·2^32 + sar(roll_cos,1)) / roll_cos), shared
    // verbatim with the camera projection chain.
    let roll_secant = crate::camera::oracle_rollsec16(roll);

    // rt = SHRD16(roll_sin * roll_sec, 23) - tan scaled by 2^24.
    let (low, high) = imul_pair_i32(roll_sin, roll_secant);
    let roll_tangent = shrd_pair_i32(low, high, 23);

    // DAT_00429946: AX·rt >>24, then ·roll_cos >>31, then ·sqrt2(16.16)
    // >>16, finally <<13 at 0042c828..0042c830.
    let (low, high) = imul_pair_i32(aspect_x, roll_tangent);
    let stage_x1 = shrd_pair_i32(low, high, 24);
    let (low, high) = imul_pair_i32(stage_x1, roll_cos);
    let stage_x2 = shrd_pair_i32(low, high, 31);
    const SQRT2_Q16: i32 = 92_682;
    let (low, high) = imul_pair_i32(stage_x2, SQRT2_Q16);
    let shear_b_base = shrd_pair_i32(low, high, 16);
    let shear_b = shear_b_base.wrapping_shl(13);

    // DAT_0042993a: rounded AY·roll_sin >>19, rounded ·sqrt2(16.16) >>16.
    let (low, high) = imul_pair_i32(aspect_y, roll_sin);
    let (low, high) = add_pair_i32(low, high, 1 << 18);
    let shear_a_base = shrd_pair_i32(low, high, 19);
    let (low, high) = imul_pair_i32(shear_a_base, SQRT2_Q16);
    let (low, high) = add_pair_i32(low, high, 1 << 15);
    let shear_a = shrd_pair_i32(low, high, 16);

    (shear_a, shear_b)
}

/// Byte-decoded roll shear coefficients from `camera_ray_setup`
/// (0042c69b..0042c717) using the retail mode-setup aspect corrections,
/// returned as `(DAT_0042993a, DAT_00429946)`. Inputs are the viewport
/// dimensions used for those aspect corrections and a full-circle roll angle.
/// The roll input is clamped exactly like DAT_0041be50 before trigonometry.
pub fn oracle_roll_shear_coefficients(viewport_width: i64, viewport_height: i64, roll: u32) -> (i32, i32) {
    roll_shear_coefficients_with_aspects(
        roll,
        crate::camera::oracle_mode_aspect_x(viewport_width, viewport_height),
        crate::camera::oracle_mode_aspect_y(viewport_width, viewport_height),
    )
}

/// Roll shear coefficients for the live square-pixel presentation path.
/// These are bit-identical to [`oracle_roll_shear_coefficients`] at native
/// 4:3 modes and remain geometrically coherent at extended wide resolutions.
pub fn roll_shear_coefficients(viewport_width: i64, viewport_height: i64, roll: u32) -> (i32, i32) {
    roll_shear_coefficients_with_aspects(
        roll,
        crate::camera::aspect_x(viewport_width, viewport_height),
        crate::camera::aspect_y(viewport_width, viewport_height),
    )
}

/// Composite roll presentation transform: the oracle's roll-dependent
/// focal scaling composed with the projection shear, as one affine matrix
/// in 2.30 fixed point mapping unsheared/unscaled source-frame pixel
/// offsets (from center) to final output offsets.
///
/// Byte evidence (`camera_ray_setup` 0042c489, `polymgr_vertex_project`
/// 00425aa0, render-pipeline.md):
///
/// - the horizontal projection coefficient scales as `KX ∝ sec(roll)`
///   (0042c5d1..0042c5f2: `DAT_0042994e ∝ q·roll_cos`, then
///   `KX = floor(2^32/DAT_0042994e)`), so horizontal screen offsets are
///   magnified by `sec(roll)` before shearing;
/// - the vertical coefficient scales as `KY ∝ cos(roll)` (0042c7f0..:
///   the KY chain multiplies by `roll_cos` outright), compressing vertical
///   offsets by `cos(roll)`;
/// - the terrain raycaster carries the SAME scaling inside its ray seeds:
///   per-column x/z step vectors `DAT_004298d2/da` derive from
///   `DAT_00429892 ∝ q·roll_cos·k7e` - ray angular spacing per column
///   shrinks by `cos(roll)`, i.e. horizontal terrain magnification grows
///   by `sec(roll)` - while the per-row ray-height slope `DAT_0042989a`
///   derives from `_DAT_00429952 ∝ AX·roll_sec·q`, rising per scanline by
///   `sec(roll)`, i.e. vertical terrain magnification shrinks by
///   `cos(roll)`. Both renderers therefore scale identically and the
///   whole-frame transform is coherent;
/// - the shear then applies `ybase += A·xraw`, `x −= B·ybase` with the
///   byte-decoded coefficients of `roll_shear_coefficients`.
///
/// Composite forward transform of center-relative pixel offsets:
///
/// ```text
/// X = sec·(1 − A·B)·dx − B·cos·dy
/// Y = A·sec·dx      + cos·dy
/// ```
///
/// with `A`/`B` the dimensionless effective shear rates (`coefficient/2^29`
/// after the projection-site ×8/high32 chain). The determinant is exactly
/// one in real arithmetic - `diag(sec,cos)` and both shears are
/// area-preserving - so the diagonal terms are BOTH `cos(roll)` at 4:3:
/// the focal scaling cancels the anamorphic squash (`cos²` horizontal vs
/// `1` vertical) that the bare shear pair would produce, which was the
/// visible horizon squeeze in banked flight. At 45° roll the composite is
/// exactly the rotation matrix; the oracle's √2 shear constants are tuned
/// for exactly that fixed point.
#[derive(Clone, Copy, Debug)]
pub struct RollComposite {
    /// Forward matrix `(m00, m01, m10, m11)` in 2.30 fixed point.
    pub fwd: [i64; 4],
    /// Inverse matrix in 2.30 fixed point (determinant-1 adjugate,
    /// renormalized by the integer determinant for accuracy).
    pub inv: [i64; 4],
}

/// Build the composite roll transform for one viewport and roll angle.
/// Roll is clamped exactly like DAT_0041be50 before trigonometry, matching
/// `roll_shear_coefficients`.
pub fn roll_composite_transform(viewport_width: i64, viewport_height: i64, roll: u32) -> RollComposite {
    let (shear_a, shear_b) = roll_shear_coefficients(viewport_width, viewport_height, roll);
    // Effective dimensionless shear rates in 2.30: the projection-site
    // chain makes displacement_px = coefficient·offset/2^29.
    let shear_a_2_30 = shear_a as i64 * 2;
    let shear_b_2_30 = shear_b as i64 * 2;

    // 2.30 sine/cosine with exact cardinal values: at zero roll the
    // transform must collapse to the exact identity center crop.
    let (_sin30, cos30) = roll_sin_cos30(roll);
    // The oracle derives secant through the truncating half-cosine-rounded
    // reciprocal chain of DAT_0042990e. Use that exact shared 2.15 integer
    // quotient, shifted from 16.16 into the composite's 2.30 representation,
    // rather than computing an independently rounded ideal reciprocal.
    let sec30 = (crate::camera::oracle_rollsec16(roll) as i64) << 14;

    let one_2_30 = 1i64 << 30;
    let shear_product = (shear_a_2_30 * shear_b_2_30) >> 30;
    let fwd_00 = (sec30 * (one_2_30 - shear_product)) >> 30;
    let fwd_01 = -((shear_b_2_30 * cos30) >> 30);
    let fwd_10 = (shear_a_2_30 * sec30) >> 30;
    let fwd_11 = cos30;

    // Inverse of a determinant-1 matrix is its adjugate; the integer
    // truncation residue in det is divided back out for accuracy.
    let determinant = ((fwd_00 * fwd_11) - (fwd_01 * fwd_10)) >> 30;
    let determinant = determinant.max(1);
    let inv = [
        (fwd_11 << 30) / determinant,
        ((-fwd_01) << 30) / determinant,
        ((-fwd_10) << 30) / determinant,
        (fwd_00 << 30) / determinant,
    ];
    RollComposite {
        fwd: [fwd_00, fwd_01, fwd_10, fwd_11],
        inv,
    }
}

/// Higher-precision form of the oracle shear/focal composite used by CPU
/// Enhanced. This is intentionally not byte-exact oracle arithmetic: the
/// byte-decoded renderer rounds the secant, tangent, shear constants, and
/// intermediate products through integer cliffs. Those cliffs are negligible
/// at native-resolution pixels but become multi-pixel discontinuities at
/// modern internal resolutions. The continuous form preserves the oracle's
/// shear/focal geometry while removing those intermediate quantization
/// steps. It still is not exact pinhole rotation except at the oracle's
/// 45-degree fixed point.
pub fn high_precision_roll_composite_transform(roll: u32) -> RollComposite {
    let (sin30, cos30) = roll_sin_cos30(roll);
    let cos30 = cos30.max(1);
    // Oracle-shaped continuous shear rates in 2.30:
    //   vertical rate   = sin(roll)·sqrt(2)/2
    //   horizontal rate = sin(roll)·sqrt(2)
    // These are the unrounded limits of the byte-decoded aspect-unity chains.
    const INV_SQRT2_Q30: i64 = 759_250_125; // round(sqrt(1/2) * 2^30)
    const SQRT2_Q30: i64 = 1_518_500_250; // round(sqrt(2) * 2^30)
    let shear_a_2_30 = (sin30 * INV_SQRT2_Q30) >> 30;
    let shear_b_2_30 = (sin30 * SQRT2_Q30) >> 30;
    // Continuous secant in 2.30. Roll is clamped well away from ±90 degrees,
    // so the positive reciprocal cannot overflow i64 in the intermediate
    // numerator.
    let sec30 = (1i64 << 60) / cos30;
    let one_2_30 = 1i64 << 30;
    let shear_product = (shear_a_2_30 * shear_b_2_30) >> 30;
    let fwd_00 = (sec30 * (one_2_30 - shear_product)) >> 30;
    let fwd_01 = -((shear_b_2_30 * cos30) >> 30);
    let fwd_10 = (shear_a_2_30 * sec30) >> 30;
    let fwd_11 = cos30;
    let determinant = ((fwd_00 * fwd_11) - (fwd_01 * fwd_10)) >> 30;
    let determinant = determinant.max(1);
    let inv = [
        (fwd_11 << 30) / determinant,
        ((-fwd_01) << 30) / determinant,
        ((-fwd_10) << 30) / determinant,
        (fwd_00 << 30) / determinant,
    ];
    RollComposite {
        fwd: [fwd_00, fwd_01, fwd_10, fwd_11],
        inv,
    }
}

/// The multiplication/×8 wrapping sequence used at projection site
/// 00425aa0: high32_signed(coefficient · wrapping_i32(value8 × 8)).
#[inline]
pub(crate) fn projection_shear_term(
    coefficient: i32,
    value_8_8: i64,
) -> i64 {
    let wrapped = (value_8_8 as i32).wrapping_mul(8);
    imul_high_i32(coefficient, wrapped) as i64
}

/// Oracle projection-site recurrence for one near-clipped camera-space
/// vertex. Returns 8.8 screen x/y plus the unmodified camera depth. Keeping
/// the pivot explicit in the camera snapshot is what makes cockpit apertures
/// byte-correct: DAT_00424478 is the viewport-center row, not the center row
/// of whatever framebuffer allocation happens to contain that viewport.
pub(crate) fn oracle_project_camera_point(
    camera: &PolyCamera,
    point: (i64, i64, i64),
) -> (i64, i64, i64) {
    let viewport_center_y8 = camera.shear_pivot_y8;
    // DAT_00429936 is additive inside ybase at the oracle projection site.
    // Production callers store that already roll-scaled displacement in
    // center_y8 and pass a unit pitch_roll_cos; the multiplication is kept
    // for tests that model a zero-roll displacement input. Never scale or
    // displace the shear pivot itself.
    let pitch_displacement8 =
        ((camera.center_y8 - viewport_center_y8) * camera.pitch_roll_cos) >> 30;
    let raw_x = (camera.kx * point.0) / point.2;
    let raw_y = (camera.ky * point.1) / point.2;
    let ybase = raw_y + pitch_displacement8 + projection_shear_term(camera.roll_shear_a, raw_x);
    let screen_x = camera.center_x8 + raw_x - projection_shear_term(camera.roll_shear_b, ybase);
    (screen_x, viewport_center_y8 + ybase, point.2)
}
