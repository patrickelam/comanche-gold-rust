//! Polygon model renderer - 3DO models into the indexed framebuffer.
//! Spec: `docs/specs/3do-format.md` render-path section.
//!
//! Architecture note per the independence decision: the oracle's scanline
//! painters are self-modifying assembly templates; what matters
//! behaviorally is the pipeline - transform → project → clip/cull →
//! depth-ordered rasterization. This is our own implementation of that
//! pipeline: integer-projected vertices, painter-sorted triangles,
//! scanline fill with per-pixel depth testing against the terrain depth
//! buffer so objects occlude correctly behind ridgelines.
//!
//! Shading is deliberately minimal at this stage: flat palette color or
//! the face's flat fallback. Textures, gouraud normals, translucency
//! classes and flipbook animation are marked extension points - the face
//! records already carry the data.

use cg_asset::three_do::Model;

mod clip;
mod diagnostics;
mod lighting;
mod projection;
mod raster;
mod render;
mod span;
mod texture;
mod transform;

pub use diagnostics::{
    poly_render_stats, reset_poly_render_stats, with_triangle_row_clip,
    with_triangle_row_stripes, PolyRenderStats,
};
pub use lighting::{
    evaluate_face_corner_lighting, evaluate_face_corner_lighting_with_instance, instance_lighting,
    InstanceLighting,
};
pub use projection::{
    high_precision_roll_composite_transform, oracle_roll_shear_coefficients,
    projection_coefficients, projection_coefficients_zoom, roll_composite_transform,
    roll_cos30, roll_shear_coefficients,
    rolled_projection_coefficients, rolled_projection_coefficients_zoom,
    rolled_projection_coefficients_zoom_enhanced, RollComposite,
};
pub use render::{
    render_instance, render_instance_animated, render_instance_attitude,
    render_instance_attitude_fogged, render_instance_attitude_fogged_scaled,
    render_instance_pose, render_instance_pose_fogged,
};
pub use texture::oracle_texture_index;

pub(crate) use projection::{oracle_project_camera_point, projection_shear_term};
pub(crate) use span::fill_triangle;
pub(crate) use transform::rotate_entry_stack;

/// A placed model instance - world-unit position and full-circle yaw.
/// (Pitch/roll arrive with object attitude rendering; most world objects
/// are yaw-only.)
pub struct Instance<'a> {
    pub model: &'a Model,
    pub x: i64,
    pub y: i64,
    pub z: i64,
    pub yaw: u32,
}

/// One entry in the oracle articulation transform stack. Entries are ordered
/// root-to-leaf by callers; vertex transformation applies them leaf-to-root,
/// matching the oracle's matrix multiplication order.
pub type AttitudeEntry = cg_mission::TransformEntry;

/// Camera parameters needed for object rendering - the oracle projection
/// chain of `polymgr_vertex_project` (00425aa0) driven from the same shared
/// raw-world-unit camera snapshot the voxel raycaster consumes.
///
/// Positions x/y/z are raw world units (2^19 per terrain cell horizontally;
/// altitudes in the object units the terrain readers produce). Screen
/// coordinates are oracle 8.8 fixed point: `kx`/`ky` are the reciprocal
/// projection coefficients (oracle KX = DAT_00424454, KY = DAT_00424458).
#[derive(Clone, Debug)]
pub struct PolyCamera {
    pub x: i64,
    pub y: i64,
    pub z: i64,
    pub yaw: u32,
    /// Mission/object lighting environment consumed by the oracle polymesh
    /// setup. `None` preserves the unlit renderer used by isolated tests.
    pub object_lighting: Option<ObjectLighting>,
    /// Horizontal projection coefficient in 8.8 screen scale. Oracle ideal
    /// at a 45-degree half-angle: `128 * viewport_width`.
    pub kx: i64,
    /// Vertical projection coefficient, negative in normal orientation.
    /// This is the independent integer KY/aspect/cotangent chain. Its
    /// effective object focal is `|ky|/256`; the voxel terrain focal is the
    /// deliberately different width-floored `V/S` chain. Do not replace this
    /// coefficient with the terrain focal: the oracle keeps the two chains
    /// separate, and their small integer discrepancy is part of the image.
    pub ky: i64,
    /// 8.8 screen coordinates of the projection center. The vertical value
    /// is normally `shear_pivot_y8` plus the caller's pitch displacement
    /// (oracle DAT_00429936); subtracting `shear_pivot_y8` recovers the
    /// additive displacement used in the projection-site `ybase` chain.
    pub center_x8: i64,
    pub center_y8: i64,
    /// 8.8 viewport-center row used as the horizontal roll-shear pivot
    /// (`DAT_00424478`), WITHOUT pitch displacement. This is often not the
    /// full framebuffer center: the forward cockpit world aperture is shorter
    /// than the frame, and using the framebuffer center vertically displaces
    /// the shear field relative to the terrain's viewport-centered seed chain.
    pub shear_pivot_y8: i64,
    /// Per-frame object depth scale - the normalized-space conversion of
    /// oracle DAT_0042995a, including its `-0xf000` near bias. Keys are
    /// `(camz0 + camz1 + camz2) * depth_scale >> 32` in the shared u32 depth
    /// space. Frame setup uses `camera::object_depth_scale_normalized`.
    pub depth_scale: u32,
    /// Roll cosine in 2.30 applied to the pitch/horizon displacement before
    /// the shear pair. Production frame setup computes DAT_00429936 with its
    /// oracle roll-cosine factor already included and therefore passes exactly
    /// `1 << 30` here; nonzero values below that are retained only for tests
    /// that model a zero-roll displacement input. Exactly `1 << 30` at zero roll.
    pub pitch_roll_cos: i64,
    /// Oracle roll shear coefficients DAT_0042993a (vertical shear from x)
    /// and DAT_00429946 (horizontal shear from y). Both are zero at zero
    /// roll. See `roll_shear_coefficients`.
    pub roll_shear_a: i32,
    pub roll_shear_b: i32,
}

/// Oracle object-lighting environment. Angles are the same full-turn
/// fixed-point values consumed by the cockpit lighting path. The occlusion
/// grid is the little-endian byte image of the 256×256 packed-dword terrain
/// self-shadow mip; byte lane 1 of each dword is the shadow level.
#[derive(Clone, Debug)]
pub struct ObjectLighting {
    pub sun_pitch_angle: u32,
    pub sun_bearing: u32,
    pub terrain_scale_bits: i32,
    pub terrain_occlusion: Option<std::sync::Arc<[u8]>>,
    /// The oracle normally selects the MMX evaluator on the capture hardware.
    pub use_mmx: bool,
}

/// One oracle transformed vertex record as seen by the polygon emitter.
/// `cam` is `(x,y,z)` in the renderer's camera-axis order; `screen` is the
/// projected 8.8 x/y pair plus the unchanged camera z in its third lane.
#[derive(Clone, Copy)]
struct OracleTriVertex {
    cam: (i64, i64, i64),
    screen: (i64, i64, i64),
    uv: (i64, i64),
    shade: u32,
}

#[cfg(test)]
mod tests {
    use super::clip::*;
    use super::lighting::*;
    use super::projection::*;
    use super::raster::*;
    use super::render::*;
    use super::*;
    use crate::Frame;
    use cg_asset::three_do::{Face, Model, Triangle, Vertex};

    fn test_model() -> Model {
        // one triangle facing the camera, flat color 42
        Model {
            name: "TEST".into(),
            header_dwords: [0; 7],
            faces: vec![Face {
                texture: String::new(),
                tex_wlog2: 0,
                tex_hlog2: 0,
                transparency_key: 0,
                rgb: [0; 3],
                specular_enable: 0,
                specular_cache_index: 0,
                flags: 0x40,
                flat_color: 42,
                texture_pixels: None,
                texture_width: 0,
                texture_height: 0,
                anim_frames: 0,
                anim_register: 0,
            }],
            vertices: vec![
                Vertex { x: -1 << 17, y: 0, z: -1 << 17, u: 0, v: 0 },
                Vertex { x: 1 << 17, y: 0, z: -1 << 17, u: 0, v: 0 },
                Vertex { x: 0, y: 0, z: 1 << 17, u: 0, v: 0 },
            ],
            triangles: vec![Triangle { flags: 0, face: 0, verts: [0, 1, 2], normals: [0, 0, 0] }],
            normals: vec![[0, 0, 0]],
            attachments: vec![],
        }
    }

    fn scaled_test_model(scale: i32) -> Model {
        let mut model = test_model();
        for vertex in &mut model.vertices {
            vertex.x *= scale;
            vertex.z *= scale;
        }
        model
    }

    /// Oracle-projection test camera for a w×h frame with the level horizon
    /// at `horizon` rows.
    fn test_cam(w: i64, h: i64, horizon: i64) -> PolyCamera {
        let (kx, ky) = projection_coefficients(w, h);
        PolyCamera {
            x: 0,
            y: 0,
            z: 0,
            yaw: 0,
            object_lighting: None,
            kx,
            ky,
            center_x8: w * 128,
            center_y8: horizon << 8,
            shear_pivot_y8: h * 128,
            depth_scale: crate::camera::oracle_projection(w, h, 1, 4, 0)
                .object_depth_scale_normalized,
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        }
    }

    #[test]
    fn roll_shear_coefficients_follow_byte_decoded_chain() {
        let (a0, b0) = roll_shear_coefficients(64, 48, 0);
        assert_eq!((a0, b0), (0, 0));
        // 0x01000000 is 1/256 turn (1.40625°). At square-pixel 64×48 aspect
        // corrections the raw fixed-point coefficients are sin·√2·2^28 for A
        // and sin·√2·2^29 for B. The extra ×8/high32 projection-site scaling
        // makes their effective screen shears sin/√2 and √2·sin respectively.
        let (a, b) = roll_shear_coefficients(64, 48, 0x0100_0000);
        let sin = 0.02454122852f64;
        let expect_a = (sin * 2f64.sqrt() * (1i64 << 28) as f64) as i64;
        let expect_b = (sin * 2f64.sqrt() * (1i64 << 29) as f64) as i64;
        assert!((a as i64 - expect_a).abs() < 4096, "a={a:#x} expect≈{expect_a:#x}");
        assert!((b as i64 - expect_b).abs() < 0x1_0000, "b={b:#x} expect≈{expect_b:#x}");
        let (an, bn) = roll_shear_coefficients(64, 48, 0u32.wrapping_sub(0x0100_0000));
        assert!(an < 0 && bn < 0, "negative roll must reverse both shear signs");
        // Controlled oracle capture at exactly 45°: DAT_0042993a/46 are
        // 0x10000121 and 0x1fffc000. Aspect ratios cancel, so the reduced
        // 64×48 viewport exercises the same 4:3 coefficient chain.
        assert_eq!(
            roll_shear_coefficients(64, 48, 0x2000_0000),
            (0x1000_0121, 0x1fff_c000)
        );
        assert_cockpit_roll_shear_pivots_at_aperture_center_not_frame_center();
    }

    #[test]
    fn presentation_roll_shear_matches_oracle_at_4x3_and_expands_wide_vertical_shear() {
        let roll = 0x1000_0000u32;
        assert_eq!(
            roll_shear_coefficients(640, 480, roll),
            oracle_roll_shear_coefficients(640, 480, roll),
        );
        let (oracle_a, _) = oracle_roll_shear_coefficients(320, 200, roll);
        let (presentation_a, _) = roll_shear_coefficients(320, 200, roll);
        assert!(
            presentation_a.abs() > oracle_a.abs(),
            "wide square-pixel shear {presentation_a:#x} must exceed compressed oracle shear {oracle_a:#x}",
        );
    }

    fn assert_cockpit_roll_shear_pivots_at_aperture_center_not_frame_center() {
        // A 48-row framebuffer containing a 36-row forward world aperture:
        // the oracle shear pivot is aperture row 18, not framebuffer row 24.
        // At 22.5° roll the six-row pivot error is several horizontal pixels,
        // enough to move a tree trunk off the terrain column it stands on.
        let roll = 0x1000_0000u32;
        let (kx, ky, shear_a, shear_b) = rolled_projection_coefficients(64, 48, roll);
        let aperture_center8 = 18i64 * 256;
        let frame_center8 = 24i64 * 256;
        let pcam = PolyCamera {
            x: 0,
            y: 0,
            z: 0,
            yaw: 0,
            object_lighting: None,
            kx,
            ky,
            center_x8: 64 * 128,
            center_y8: aperture_center8,
            shear_pivot_y8: aperture_center8,
            depth_scale: crate::camera::object_depth_scale_normalized(64, 48, 1, 4, roll),
            pitch_roll_cos: roll_cos30(roll),
            roll_shear_a: shear_a,
            roll_shear_b: shear_b,
        };
        // One cell right, one cell up, four cells forward in camera space.
        let p = (1i64 << 19, 1i64 << 19, 4i64 << 19);
        let projected = oracle_project_camera_point(&pcam, p);
        let xraw = (pcam.kx * p.0) / p.2;
        let yr = (pcam.ky * p.1) / p.2;
        let ybase = yr + projection_shear_term(shear_a, xraw);
        let expected_x = pcam.center_x8 + xraw - projection_shear_term(shear_b, ybase);
        assert_eq!(projected.0, expected_x);
        assert_eq!(projected.1, aperture_center8 + ybase);

        // Quantify the legacy framebuffer-center defect this regression
        // blocks: ybase would have been offset by aperture-center minus
        // frame-center before feeding the horizontal shear multiplier.
        let wrong_ybase = ybase + aperture_center8 - frame_center8;
        let wrong_x = pcam.center_x8 + xraw - projection_shear_term(shear_b, wrong_ybase);
        let error_rows8 = (wrong_x - projected.0).abs();
        assert!(
            error_rows8 >= 2 * 256,
            "six-row cockpit pivot error must move the rolled projection by at least two pixels; got {error_rows8}/256"
        );

        // C1M1 replay frame 990 is the controlled regression case: neutral
        // cockpit aperture center 186 inside a 480-row frame, player roll
        // -13.236°. The 54-row pivot error must land in the measured 17-18
        // pixel horizontal object-layer displacement range.
        let capture_roll = (-157913990i32) as u32;
        let (_, _, _, capture_shear_b) = rolled_projection_coefficients(640, 480, capture_roll);
        let aperture_center8 = 186i64 * 256;
        let frame_center8 = 240i64 * 256;
        let base = projection_shear_term(capture_shear_b, 0);
        let wrong = projection_shear_term(capture_shear_b, aperture_center8 - frame_center8);
        let capture_error8 = (wrong - base).abs();
        assert!(
            (16 * 256..=18 * 256).contains(&capture_error8),
            "frame-990 cockpit pivot error must be 17-18 horizontal pixels; got {capture_error8}/256"
        );
    }

    #[test]
    fn roll_composite_has_no_anamorphic_squash() {
        // The byte-decoded focal scaling (KX ∝ sec, KY ∝ cos) composed with
        // the projection shear must keep the composite diagonal uniform:
        // both diagonal terms of the forward matrix are cos(roll) at 4:3,
        // so the image zooms slightly but never squeezes anamorphically.
        // The bare shear pair WITHOUT the focal scaling leaves diagonal
        // terms cos²(roll) vs 1 - the horizon squash this test guards.
        let one = (1i64 << 30) as f64;
        for &roll in &[0x0800_0000u32, 0x1000_0000, 0x1800_0000, 0x2000_0000, 0x2200_0000] {
            for sign in [1i64, -1] {
                let r = if sign == 1 { roll } else { 0u32.wrapping_sub(roll) };
                let comp = roll_composite_transform(320, 200, r);
                let turns = roll as f64 / 4294967296.0;
                let cos = (turns * 2.0 * std::f64::consts::PI).cos();
                let m00 = comp.fwd[0] as f64 / one;
                let m11 = comp.fwd[3] as f64 / one;
                // Diagonal uniformity is the squash-free invariant.
                assert!(
                    (m00 / m11 - 1.0).abs() < 0.02,
                    "roll {r:#x}: diagonal ratio {} - anamorphic squash",
                    m00 / m11
                );
                // With unity square-pixel aspect corrections both diagonal
                // terms are cos(roll) within integer truncation noise.
                assert!(
                    (m00 - cos).abs() < 0.02 && (m11 - cos).abs() < 0.001,
                    "roll {r:#x}: m00={m00} m11={m11} cos={cos}"
                );
                // Determinant one: the transform chain is area-preserving.
                let det = (comp.fwd[0] as f64 * comp.fwd[3] as f64
                    - comp.fwd[1] as f64 * comp.fwd[2] as f64)
                    / (one * one);
                assert!((det - 1.0).abs() < 0.02, "roll {r:#x}: det={det}");
            }
        }
    }

    #[test]
    fn roll_composite_is_exact_rotation_at_45_degrees() {
        // The oracle's √2 shear constants are tuned so the composite of
        // focal scaling and shear is exactly the rotation matrix at 45°:
        // m00 = m11 = cos, m01 = −sin, m10 = sin.
        let one = (1i64 << 30) as f64;
        let comp = roll_composite_transform(320, 240, 0x2000_0000);
        let s = (1.0f64 / 2.0).sqrt();
        let m00 = comp.fwd[0] as f64 / one;
        let m01 = comp.fwd[1] as f64 / one;
        let m10 = comp.fwd[2] as f64 / one;
        let m11 = comp.fwd[3] as f64 / one;
        assert!((m00 - s).abs() < 0.02, "m00={m00}");
        assert!((m11 - s).abs() < 0.02, "m11={m11}");
        assert!((m01 + s).abs() < 0.02, "m01={m01}");
        assert!((m10 - s).abs() < 0.02, "m10={m10}");
        // Zero roll collapses to the exact identity.
        let z = roll_composite_transform(320, 240, 0);
        assert_eq!(z.fwd, [1i64 << 30, 0, 0, 1i64 << 30]);
    }

    #[test]
    fn high_precision_roll_composite_preserves_oracle_geometry_without_integer_cliffs() {
        let one = (1i64 << 30) as f64;
        for roll in [0x0000_0001u32, 0x0800_0000, 0x1400_0000, 0x2000_0000, 0x2200_0000] {
            let comp = high_precision_roll_composite_transform(roll);
            let turns = roll as f64 / 4294967296.0;
            let cos = (turns * 2.0 * std::f64::consts::PI).cos();
            let m00 = comp.fwd[0] as f64 / one;
            let m11 = comp.fwd[3] as f64 / one;
            assert!((m00 - cos).abs() < 2e-6, "roll {roll:#x}: m00={m00} cos={cos}");
            assert!((m11 - cos).abs() < 2e-6, "roll {roll:#x}: m11={m11} cos={cos}");
            let det = (comp.fwd[0] as f64 * comp.fwd[3] as f64
                - comp.fwd[1] as f64 * comp.fwd[2] as f64)
                / (one * one);
            assert!((det - 1.0).abs() < 2e-6, "roll {roll:#x}: det={det}");
        }
        // The shear/focal composite is exact rotation at the oracle's 45°
        // fixed point, but not at arbitrary intermediate angles.
        let forty_five = high_precision_roll_composite_transform(0x2000_0000);
        let s = (1.0f64 / 2.0).sqrt();
        assert!((forty_five.fwd[0] as f64 / one - s).abs() < 2e-6);
        assert!((forty_five.fwd[3] as f64 / one - s).abs() < 2e-6);
        assert!((forty_five.fwd[1] as f64 / one + s).abs() < 2e-6);
        assert!((forty_five.fwd[2] as f64 / one - s).abs() < 2e-6);
        // A small input-angle step produces a small matrix step everywhere in
        // the clamped range: unlike the byte-decoded constant chain, there
        // are no piecewise-constant dead zones followed by multi-pixel jumps.
        for roll in (0x0100_0000u32..0x2200_0000).step_by(0x0100_0000) {
            let a = high_precision_roll_composite_transform(roll);
            let b = high_precision_roll_composite_transform(roll + 0x1000);
            for index in 0..4 {
                let delta = (a.fwd[index] - b.fwd[index]).abs() as f64 / one;
                assert!(delta < 5e-5, "roll {roll:#x} matrix[{index}] delta {delta}");
            }
        }
        // Zero remains an exact identity so the enhanced path does not
        // perturb level flight.
        let zero = high_precision_roll_composite_transform(0);
        assert_eq!(zero.fwd, [1i64 << 30, 0, 0, 1i64 << 30]);
    }

    #[test]
    fn roll_composite_inverse_roundtrips() {
        // Forward-then-inverse of representative offsets must return the
        // input within integer rounding - the coherence the compositor and
        // the HUD-marker forward mapping rely on.
        let comp = roll_composite_transform(320, 200, 0x1400_0000);
        for &(dx, dy) in &[(0i64, 0i64), (100, 50), (-120, 30), (40, -80), (-60, -70)] {
            let fx = (comp.fwd[0] * dx + comp.fwd[1] * dy + (1i64 << 29)) >> 30;
            let fy = (comp.fwd[2] * dx + comp.fwd[3] * dy + (1i64 << 29)) >> 30;
            let bx = (comp.inv[0] * fx + comp.inv[1] * fy + (1i64 << 29)) >> 30;
            let by = (comp.inv[2] * fx + comp.inv[3] * fy + (1i64 << 29)) >> 30;
            assert!(
                (bx - dx).abs() <= 1 && (by - dy).abs() <= 1,
                "({dx},{dy}) -> ({fx},{fy}) -> ({bx},{by})"
            );
        }
    }

    #[test]
    fn projection_coefficients_match_spec_algebra() {
        // Byte-proven integer chain at width 320/default zoom: q is floored
        // to floor(0x20000/320)=0x199 before the reciprocal, so KX is 41020,
        // not the continuous ideal 128·W=40960. The live square-pixel
        // presentation uses unity vertical aspect, so KY follows the same
        // width-derived scale rather than the retail physical-display
        // correction at the legacy 320×200 logical aspect.
        let (kx, ky) = projection_coefficients(320, 200);
        assert_eq!(kx, 41020);
        assert_eq!(ky, -40959);
        // a point at cam_x == cam_z projects exactly focal_x pixels right
        // of center: focal_x = W/2 for the 90-degree horizontal field.
        let cz = 4i64 << 19;
        let xraw8 = (kx * cz) / cz;
        assert_eq!(xraw8 / 256, 160);
        // vertical: cam_y == cam_z now projects at the same width-derived
        // focal scale. The oracle reciprocal/table quantization truncates
        // this exact-depth sample one row short of the continuous 160-row
        // ideal, a subpixel integer-chain artifact rather than aspect squash.
        let yr8 = (ky * cz) / cz;
        assert_eq!(yr8 / 256, -159);
    }

    #[test]
    fn projection_coefficients_preserve_oracle_chain_at_native_4x3() {
        // At the oracle's native square-pixel 4:3 modes the retail aspect
        // corrections and the modern presentation corrections are both unity,
        // so the live coefficients remain the byte-decoded oracle values.
        let (kx, ky) = projection_coefficients(640, 480);
        let oracle = crate::camera::oracle_projection(640, 480, 1, 4, 0);
        let presentation = crate::camera::presentation_projection(640, 480, 1, 4, 0);
        assert_eq!((kx, ky), (i64::from(oracle.kx), i64::from(oracle.ky)));
        assert_eq!((oracle.kx, oracle.ky), (presentation.kx, presentation.ky));
    }

    #[test]
    fn depth_key_matches_shared_terrain_space() {
        // An object at planar camera z lands in the same normalized depth
        // the terrain marcher writes at that distance (net z_world >> 13),
        // except for the byte-proven `-0xf000` DAT_0042995a bias: exact-contact
        // objects intentionally key slightly nearer than the terrain frontier.
        let z_world = 40i64 << 19; // 40 cells
        let zsum = z_world * 3;
        let scale = crate::camera::oracle_projection(64, 48, 1, 4, 0)
            .object_depth_scale_normalized;
        let legacy_wide_key = ((zsum as u64 * scale as u64) >> 32) as u32;
        let key = scaled_depth_key(zsum as u64, scale);
        assert_eq!(key, legacy_wide_key, "stock-range keys keep their legacy numeric value");
        assert!(key < u16::MAX as u32, "this stock-range fixture is inside the old u16 span");
        let expect = (z_world >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
        assert!(key < expect && expect - key <= 3, "key={key} expect={expect}");
    }

    fn fixture_terrain_accumulator(cells: i64) -> i64 {
        // With S=2048 the normalized conversion is exactly one depth unit per
        // 1/64 cell, the same shared scale object keys use at default zoom.
        cells * 64 << 10
    }

    fn fixture_depth_keys(hill_cells: i64, object_cells: i64) -> (u64, u64) {
        let terrain_key = crate::camera::normalized_terrain_depth(
            fixture_terrain_accumulator(hill_cells),
            2048,
        );
        let z_world = object_cells << 19;
        let scale = crate::camera::oracle_projection(64, 48, 1, 4, 0)
            .object_depth_scale_normalized;
        let object_key = scaled_depth_key((z_world as u64) * 3, scale);
        (u64::from(terrain_key), u64::from(object_key))
    }

    fn distant_object_fixture(object_cells: i64, hill_cells: i64, ridge_row: Option<usize>) -> Frame {
        let mut frame = Frame::new(64, 48);
        let terrain_key = crate::camera::normalized_terrain_depth(
            fixture_terrain_accumulator(hill_cells),
            2048,
        );
        match ridge_row {
            Some(row) => frame.depth[row * 64..].fill(terrain_key),
            None => frame.depth.fill(terrain_key),
        }
        let model = scaled_test_model(300);
        let cam = test_cam(64, 48, 24);
        let inst = Instance {
            model: &model,
            x: 0,
            y: 0,
            z: -(object_cells << 19),
            yaw: 0,
        };
        render_instance(&mut frame, &inst, &cam, crate::voxel_sin, crate::voxel_cos);
        frame
    }

    #[test]
    fn distant_object_depth_key_stays_ordered_behind_far_terrain() {
        // Enhanced-range objects can be visible beyond the old 1024-cell u16
        // span. The hill at 1100 cells and object at 1300 cells must remain
        // far-to-far ordered rather than letting the object key wrap near.
        let (hill_key, object_key) = fixture_depth_keys(1100, 1300);
        assert!(
            object_key > hill_key,
            "object key {object_key} must remain farther than hill key {hill_key}"
        );
    }

    #[test]
    fn very_distant_object_depth_key_does_not_wrap_input_zsum() {
        // Past roughly 2730 cells, even the unscaled three-camera-z sum no
        // longer fits u32. Keep that source wide as well; truncating here is
        // a second near-wrap independent of the old u16 depth lane.
        let (hill_key, object_key) = fixture_depth_keys(2900, 3100);
        assert!(
            object_key > hill_key,
            "wide-zsum object key {object_key} must remain farther than hill key {hill_key}"
        );
    }

    #[test]
    fn distant_scanline_object_behind_hill_is_occluded() {
        let frame = distant_object_fixture(1300, 1100, None);
        assert!(
            !frame.pixels.iter().any(|&p| p == 42),
            "far object wrapped near and drew through the hill"
        );
    }

    #[test]
    fn distant_scanline_object_in_front_of_hill_remains_visible() {
        let frame = distant_object_fixture(900, 1100, None);
        assert!(
            frame.pixels.iter().any(|&p| p == 42),
            "object nearer than the far hill must still draw"
        );
    }

    #[test]
    fn distant_scanline_object_partly_above_ridge_remains_partly_visible() {
        let frame = distant_object_fixture(1300, 1100, Some(24));
        let above = frame.pixels[..24 * 64].iter().filter(|&&p| p == 42).count();
        let below = frame.pixels[24 * 64..].iter().filter(|&&p| p == 42).count();
        assert!(above > 0, "object silhouette above the ridge should remain visible");
        assert_eq!(below, 0, "object silhouette behind the ridge must stay occluded");
    }

    #[test]
    fn tiny_distant_point_depth_test_honors_far_hill_order() {
        let q = |whole: i64, frac256: i64| whole * 256 + frac256;
        let plot_point = |frame: &mut Frame, key| {
            fill_triangle(
                frame,
                [q(10, 48), q(10, 208), q(10, 48)],
                [q(20, 48), q(20, 48), q(20, 208)],
                [1 << 20; 3],
                [(0, 0); 3],
                42,
                None,
                key,
                0x40,
                None,
                None,
            );
        };
        let scale = crate::camera::oracle_projection(64, 48, 1, 4, 0)
            .object_depth_scale_normalized;
        let key_at = |cells: i64| {
            let z_world = cells << 19;
            scaled_depth_key((z_world as u64) * 3, scale)
        };

        let mut behind = Frame::new(64, 48);
        let hill_key = crate::camera::normalized_terrain_depth(
            fixture_terrain_accumulator(1100),
            2048,
        );
        behind.depth.fill(hill_key);
        plot_point(&mut behind, key_at(1300));
        assert!(
            behind.pixels.iter().all(|&p| p != 42),
            "tiny far point/LOD pixel must be hidden by the nearer hill"
        );

        let mut front = Frame::new(64, 48);
        front.depth.fill(hill_key);
        plot_point(&mut front, key_at(900));
        assert!(
            front.pixels.iter().any(|&p| p == 42),
            "tiny point/LOD pixel nearer than the hill must remain visible"
        );
    }

    #[test]
    fn triangle_renders_into_frame() {
        let model = test_model();
        let mut frame = Frame::new(64, 48);
        let cam = test_cam(64, 48, 24);
        let inst = Instance {
            model: &model,
            x: 0,
            y: 0,
            z: -(4 << 19),
            yaw: 0,
        };
        render_instance(&mut frame, &inst, &cam, crate::voxel_sin, crate::voxel_cos);
        let count = frame.pixels.iter().filter(|&&p| p == 42).count();
        assert!(count > 8, "triangle should paint pixels, got {count}");
    }

    #[test]
    fn object_diffuse_rows_match_byte_decoded_mmx_and_scalar_paths() {
        let mut face_model = test_model();
        let face = &mut face_model.faces[0];
        face.flags = 0;
        let lighting = InstanceLighting {
            diffuse_scale: 0xc8,
            ambient_base: 0x30,
            diffuse_light: [0x1000_000, 0, 0],
            specular_light: [0, 0, 0],
            use_mmx: true,
        };
        // Positive full alignment: MMX saturates +0x8000 to +0x7fff, so the
        // object coefficients produce primary 147, illumination 294, row 36.
        assert_eq!(evaluate_object_vertex_light([0x8000, 0, 0], face, &lighting, 0, true), 294 << 5);
        assert_eq!(evaluate_object_vertex_light([0x8000, 0, 0], face, &lighting, 0, false), 296 << 5);
        // Negative alignment uses logical-right-shift-by-3 of the negated
        // dword, producing primary 60 and row 15.
        assert_eq!(evaluate_object_vertex_light([-0x8000, 0, 0], face, &lighting, 0, true), 120 << 5);
        // Winding polarity is a bitwise XOR, not a sign flip: positive dot
        // 127 becomes folded negative -128 under all-ones polarity.
        assert_eq!(evaluate_object_vertex_light([0x8000, 0, 0], face, &lighting, !0, true), 120 << 5);
    }

    #[test]
    fn object_specular_cache_index_selects_oracle_power_lanes() {
        let mut face_model = test_model();
        let face = &mut face_model.faces[0];
        face.flags = 0;
        face.specular_enable = 4;
        let lighting = InstanceLighting {
            diffuse_scale: 0xc8,
            ambient_base: 0x30,
            diffuse_light: [0, 0, 0],
            specular_light: [0x1000_000, 0, 0],
            use_mmx: true,
        };
        // MMX specular dot is 127, level is 128. The cache lanes are diffuse
        // 48, level 128, level²/256=64, and fourth-power-ish 16. Shift 4 then
        // >>8 contributes 3, 8, 4, and 1 respectively atop illumination 96.
        for (index, added) in [(0u8, 3u32), (1, 8), (2, 4), (3, 1)] {
            face.specular_cache_index = index;
            assert_eq!(
                evaluate_object_vertex_light([0x8000, 0, 0], face, &lighting, 0, true),
                (96 + added) << 5,
                "cache lane {index}"
            );
        }
    }

    #[test]
    fn object_shadow_coefficients_use_object_defaults_and_scale_bits() {
        let mut grid = vec![0u8; 256 * 256 * 4];
        grid[1] = 8;
        // At scale bits 19 byte 8 is 0x80000 world units before the >>14
        // reduction, so occlusion 32 lowers diffuse 200→168 and ambient 48→40.
        assert_eq!(object_shadow_coefficients(-0x10_0000, 0, -0x10_0000, 19, Some(&grid)), (168, 40));
        // Negative altitude is a huge unsigned dword in the oracle comparison
        // and skips the shadow reduction even in a deep shadow byte.
        grid[1] = 0xff;
        assert_eq!(object_shadow_coefficients(-0x10_0000, -1, -0x10_0000, 19, Some(&grid)), (200, 48));
    }

    #[test]
    fn animation_register_selects_consecutive_face_record() {
        let mut model = test_model();
        model.faces[0].anim_frames = 2;
        model.faces[0].anim_register = 1;
        model.faces.push(Face {
            texture: String::new(),
            tex_wlog2: 0,
            tex_hlog2: 0,
            transparency_key: 0,
            rgb: [0; 3],
            specular_enable: 0,
            specular_cache_index: 0,
            flags: 0x40,
            flat_color: 43,
            texture_pixels: None,
            texture_width: 0,
            texture_height: 0,
            anim_frames: 0,
            anim_register: 0,
        });
        assert_eq!(animated_face_index(&model, 0, &[0; 8]), 0);
        let mut regs = [0u8; 8];
        regs[1] = 1;
        assert_eq!(animated_face_index(&model, 0, &regs), 1);

        let mut frame = Frame::new(64, 48);
        let cam = test_cam(64, 48, 24);
        let inst = Instance { model: &model, x: 0, y: 0, z: -(4 << 19), yaw: 0 };
        render_instance_animated(&mut frame, &inst, &cam, crate::voxel_sin, crate::voxel_cos, &regs);
        assert!(frame.pixels.iter().any(|&p| p == 43), "frame-one face paints");
        assert!(!frame.pixels.iter().any(|&p| p == 42), "frame-zero face is replaced");
    }

    #[test]
    fn object_tracks_terrain_across_camera_altitudes() {
        // The object-swimming regression probe: an object base sitting on
        // flat terrain must project to the same screen row as the terrain
        // surface at its position, across a sweep of camera altitudes, and
        // must stay visible against the terrain depth frontier throughout
        // (crossover occlusion consistent). Rows are compared between the
        // two independent renderer paths: the voxel column marcher's depth
        // buffer versus the oracle polygon projection chain.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        // flat terrain world height: byte 10 at scale 20 → 10 << 17.
        let ground = 10i64 << 17;
        let obj_x = 32i64 << 19;
        // 20 cells along oracle camera forward (negative z at yaw zero):
        // close enough to measure, far enough that the terrain contact point
        // stays inside the frame even from the highest probed altitude
        // (lower camera positions see nearer terrain at the bottom edge -
        // the contact row then legitimately leaves the screen).
        let obj_z = (32i64 << 19) - (20 << 19);
        let model = test_model();
        let planar_depth_key = ((20i64 << 19) >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
        for alt_above in [2i64, 5, 9, 17, 33, 40] {
            let cam_alt = ground + (alt_above << 17);
            let mut frame = Frame::new(64, 48);
            let horizon = 24i32;
            let vcam = Camera {
                x: 32i64 << 19,
                z: 32i64 << 19,
                alt: cam_alt,
                angle: 0,
                roll: 0,
                horizon,
            };
            let params = RenderParams::default();
            render(&mut frame, &terrain, &vcam, &params);
            // center column: find the row whose terrain depth matches the
            // object distance - the terrain-contact row through the depth
            // path. Depth decreases monotonically down the column.
            let col = 32usize;
            let mut contact_row = None;
            for row in 0..48usize {
                let d = frame.depth[row * 64 + col];
                if d != u32::MAX && d <= planar_depth_key {
                    contact_row = Some(row as i64);
                    break;
                }
            }
            // object base row through the polygon projection path
            let (kx, ky) = projection_coefficients(64, 48);
            let pcam = PolyCamera {
                x: 32i64 << 19,
                y: cam_alt,
                z: 32i64 << 19,
                yaw: 0,
                object_lighting: None,
                kx,
                ky,
                center_x8: 64 * 128,
                center_y8: (horizon as i64) << 8,
                shear_pivot_y8: 48 * 128,
                depth_scale: crate::camera::object_depth_scale_normalized(64, 48, 1, 4, 0),
                pitch_roll_cos: 1 << 30,
                roll_shear_a: 0,
                roll_shear_b: 0,
            };
            let cz = pcam.z - obj_z; // oracle yaw-zero depth is -dz
            let cy = ground - cam_alt;
            let base_row = (pcam.center_y8 + (pcam.ky * cy) / cz) >> 8;
            let contact = contact_row.expect("terrain must reach the object distance");
            assert!(
                (contact - base_row).abs() <= 2,
                "alt+{alt_above}: terrain contact row {contact} vs object base row {base_row}"
            );
            // crossover occlusion: the object body clears the surface and
            // its key is nearer than the terrain behind it - it must paint.
            // (Ground-contact embedding is correct occlusion, not failure.)
            let inst = Instance { model: &model, x: obj_x, y: ground + (4 << 17), z: obj_z, yaw: 0 };
            render_instance(&mut frame, &inst, &pcam, crate::voxel_sin, crate::voxel_cos);
            let count = frame.pixels.iter().filter(|&&p| p == 42).count();
            assert!(count >= 1, "alt+{alt_above}: object occluded by terrain, only {count} px");
        }
    }

    #[test]
    fn rendered_pitch_displacement_scales_with_roll_cos() {
        // DAT_00429936 carries roll_cos in addition to KY's roll_cos focal
        // compression. The projection consumes a canonical zero-roll horizon
        // so terrain can inverse-map the same composite; therefore the polygon
        // renderer itself must scale the pitch displacement. At a 14-row pitch
        // displacement and 45° roll this moves geometry by about four rows -
        // the vertical bobbing seen when trees/buildings were projected with
        // the unscaled horizon while terrain used the rolled vertical scale.
        let roll = 0x2000_0000u32;
        let horizon = 10i64;
        let (kx, ky, shear_a, shear_b) = rolled_projection_coefficients(64, 48, roll);
        let model = test_model();
        let measure = |pitch_roll_cos: i64| {
            let mut frame = Frame::new(64, 48);
            let pcam = PolyCamera {
                x: 0,
                y: 0,
                z: 0,
                yaw: 0,
                object_lighting: None,
                kx,
                ky,
                center_x8: 64 * 128,
                center_y8: horizon << 8,
                shear_pivot_y8: 48 * 128,
                depth_scale: crate::camera::object_depth_scale_normalized(64, 48, 1, 4, 0),
                pitch_roll_cos,
                roll_shear_a: shear_a,
                roll_shear_b: shear_b,
            };
            let inst = Instance { model: &model, x: 0, y: 0, z: -(4 << 19), yaw: 0 };
            render_instance(&mut frame, &inst, &pcam, crate::voxel_sin, crate::voxel_cos);
            let mut count = 0i64;
            let mut row_sum = 0i64;
            for row in 0..48i64 {
                for col in 0..64usize {
                    if frame.pixels[row as usize * 64 + col] == 42 {
                        count += 1;
                        row_sum += row;
                    }
                }
            }
            assert!(count > 8, "probe triangle did not render: {count} pixels");
            row_sum as f64 / count as f64
        };
        let unscaled_row = measure(1 << 30);
        let rolled_row = measure(roll_cos30(roll));
        let shift = rolled_row - unscaled_row;
        assert!(
            (3.0..=5.0).contains(&shift),
            "roll-cos pitch scaling shifted rendered centroid by {shift} rows \
             (unscaled {unscaled_row}, rolled {rolled_row})"
        );
    }

    #[test]
    fn pitched_object_tracks_terrain_projection_at_high_resolution() {
        // Pitch uses two independent oracle quanta: terrain receives CA in
        // ray-height units while objects receive DAT_00429936 in 8.8 screen
        // rows. At low resolution a systematic focal mismatch can hide inside
        // the contact tolerance; sweep pitch at a larger aperture so any
        // proportional vertical stretch becomes visible.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let ground = 10i64 << 17;
        let frame_w = 160i64;
        let frame_h = 120i64;
        let horizon = frame_h as i32 / 2;
        let cam_x = 32i64 << 19;
        let cam_z = 32i64 << 19;
        let cam_alt = ground + (9i64 << 17);
        let cz = 28i64 << 19;
        let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
        let (kx, ky, shear_a, shear_b) = rolled_projection_coefficients(frame_w, frame_h, 0);
        let mut probes = 0usize;
        for pitch in [
            0u32,
            cg_mission::oracle_angle_degrees(8),
            0u32.wrapping_sub(cg_mission::oracle_angle_degrees(8)),
            cg_mission::oracle_angle_degrees(16),
            0u32.wrapping_sub(cg_mission::oracle_angle_degrees(16)),
        ] {
            let mut frame = Frame::new(frame_w as usize, frame_h as usize);
            let vcam = Camera {
                x: cam_x,
                z: cam_z,
                alt: cam_alt,
                angle: 0,
                roll: 0,
                horizon,
            };
            let params = RenderParams {
                camera_pitch: pitch,
                ..RenderParams::default()
            };
            render(&mut frame, &terrain, &vcam, &params);
            let object_pitch8 = crate::camera::presentation_object_pitch_displacement8(
                frame_w,
                frame_h,
                1,
                4,
                0,
                pitch,
            );
            let pcam = PolyCamera {
                x: cam_x,
                y: cam_alt,
                z: cam_z,
                yaw: 0,
                object_lighting: None,
                kx,
                ky,
                center_x8: frame_w * 128,
                center_y8: ((horizon as i64) << 8) + object_pitch8 as i64,
                shear_pivot_y8: (horizon as i64) << 8,
                depth_scale: crate::camera::object_depth_scale_normalized(
                    frame_w, frame_h, 1, 4, 0,
                ),
                pitch_roll_cos: 1 << 30,
                roll_shear_a: shear_a,
                roll_shear_b: shear_b,
            };
            for cx_cells in [-8i64, 0, 8] {
                let cx = cx_cells << 19;
                let cy = ground - cam_alt;
                let screen_x = (pcam.center_x8 + (pcam.kx * cx) / cz) >> 8;
                let base_row = (pcam.center_y8 + (pcam.ky * cy) / cz) >> 8;
                if !(1..frame_w - 1).contains(&screen_x) || !(0..frame_h).contains(&base_row) {
                    continue;
                }
                let mut contact_row = None;
                for row in 0..frame_h as usize {
                    let d = frame.depth[row * frame_w as usize + screen_x as usize];
                    if d != u32::MAX && d <= depth_key {
                        contact_row = Some(row as i64);
                        break;
                    }
                }
                let contact = contact_row.expect("pitched terrain ray must reach object depth");
                probes += 1;
                assert!(
                    (contact - base_row).abs() <= 3,
                    "pitch {pitch:#x} cx {cx_cells}: terrain contact row {contact} \
                     vs object base row {base_row} at col {screen_x}"
                );
            }
        }
        assert!(probes >= 12, "too few flat-terrain pitch probes landed on screen: {probes}");
    }

    #[test]
    fn pitched_object_tracks_sloped_bilinear_terrain_at_high_resolution() {
        // Same registration probe as the flat-terrain pitch sweep, but with
        // the object base placed on the rendered bilinear heightfield rather
        // than a nearest-cell physics plane. This separates projection
        // stretch from mission-authored/direct-height embedding.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|i| {
                let x = (i % size) as i32;
                let z = (i / size) as i32;
                (30 + x * 2 - z).clamp(8, 120) as u8
            })
            .collect();
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let frame_w = 320i64;
        let frame_h = 240i64;
        let horizon = frame_h as i32 / 2;
        let cam_x = 32i64 << 19;
        let cam_z = 32i64 << 19;
        let cam_alt = 134i64 << 17;
        let (kx, ky, shear_a, shear_b) = rolled_projection_coefficients(frame_w, frame_h, 0);
        let mut probes = 0usize;
        for pitch in [
            0u32,
            cg_mission::oracle_angle_degrees(12),
            0u32.wrapping_sub(cg_mission::oracle_angle_degrees(12)),
        ] {
            let mut frame = Frame::new(frame_w as usize, frame_h as usize);
            let vcam = Camera {
                x: cam_x,
                z: cam_z,
                alt: cam_alt,
                angle: 0,
                roll: 0,
                horizon,
            };
            let params = RenderParams {
                camera_pitch: pitch,
                ..RenderParams::default()
            };
            render(&mut frame, &terrain, &vcam, &params);
            let object_pitch8 = crate::camera::presentation_object_pitch_displacement8(
                frame_w,
                frame_h,
                1,
                4,
                0,
                pitch,
            );
            let pcam = PolyCamera {
                x: cam_x,
                y: cam_alt,
                z: cam_z,
                yaw: 0,
                object_lighting: None,
                kx,
                ky,
                center_x8: frame_w * 128,
                center_y8: ((horizon as i64) << 8) + object_pitch8 as i64,
                shear_pivot_y8: (horizon as i64) << 8,
                depth_scale: crate::camera::object_depth_scale_normalized(
                    frame_w, frame_h, 1, 4, 0,
                ),
                pitch_roll_cos: 1 << 30,
                roll_shear_a: shear_a,
                roll_shear_b: shear_b,
            };
            for (cx_cells, cz_cells) in [(-6i64, 24i64), (0, 28), (6, 32)] {
                let world_x = cam_x + (cx_cells << 19);
                let world_z = cam_z - (cz_cells << 19);
                let ground = terrain.height_world(world_x as i32, world_z as i32) as i64;
                let cx = cx_cells << 19;
                let cz = cz_cells << 19;
                let cy = ground - cam_alt;
                let screen_x = (pcam.center_x8 + (pcam.kx * cx) / cz) >> 8;
                let base_row = (pcam.center_y8 + (pcam.ky * cy) / cz) >> 8;
                if !(1..frame_w - 1).contains(&screen_x) || !(0..frame_h).contains(&base_row) {
                    continue;
                }
                let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
                let mut contact_row = None;
                for row in 0..frame_h as usize {
                    let d = frame.depth[row * frame_w as usize + screen_x as usize];
                    if d != u32::MAX && d <= depth_key {
                        contact_row = Some(row as i64);
                        break;
                    }
                }
                let contact = contact_row.expect("sloped terrain ray must reach object depth");
                probes += 1;
                assert!(
                    (contact - base_row).abs() <= 3,
                    "pitch {pitch:#x} probe ({cx_cells},{cz_cells}): terrain contact row {contact} \
                     vs bilinear object base row {base_row} at col {screen_x}"
                );
            }
        }
        assert!(probes >= 6, "too few sloped-terrain pitch probes landed on screen: {probes}");
    }

    #[test]
    fn pitched_banked_object_tracks_terrain_projection_at_high_resolution() {
        // The zero-pitch bank probes do not exercise the interaction between
        // CA pitch in the terrain ray seeds and the roll-scaled DAT_00429936
        // object displacement. Sweep both pitch signs at a nonzero bank using
        // the same production-style projection construction as the mission.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let ground = 10i64 << 17;
        let frame_w = 160i64;
        let frame_h = 120i64;
        let horizon = frame_h as i32 / 2;
        let cam_x = 32i64 << 19;
        let cam_z = 32i64 << 19;
        let cam_alt = ground + (9i64 << 17);
        let roll = 0x1000_0000u32; // 22.5 degrees
        let mut probes = 0usize;
        for pitch in [
            cg_mission::oracle_angle_degrees(8),
            0u32.wrapping_sub(cg_mission::oracle_angle_degrees(8)),
            cg_mission::oracle_angle_degrees(16),
            0u32.wrapping_sub(cg_mission::oracle_angle_degrees(16)),
        ] {
            let mut frame = Frame::new(frame_w as usize, frame_h as usize);
            let vcam = Camera {
                x: cam_x,
                z: cam_z,
                alt: cam_alt,
                angle: 0,
                roll,
                horizon,
            };
            let params = RenderParams {
                camera_pitch: pitch,
                ..RenderParams::default()
            };
            render(&mut frame, &terrain, &vcam, &params);
            let (kx, ky, shear_a, shear_b) =
                rolled_projection_coefficients(frame_w, frame_h, roll);
            let object_pitch8 = crate::camera::presentation_object_pitch_displacement8(
                frame_w,
                frame_h,
                1,
                4,
                roll,
                pitch,
            );
            let pcam = PolyCamera {
                x: cam_x,
                y: cam_alt,
                z: cam_z,
                yaw: 0,
                object_lighting: None,
                kx,
                ky,
                center_x8: frame_w * 128,
                center_y8: ((horizon as i64) << 8) + object_pitch8 as i64,
                shear_pivot_y8: (horizon as i64) << 8,
                depth_scale: crate::camera::object_depth_scale_normalized(
                    frame_w, frame_h, 1, 4, roll,
                ),
                pitch_roll_cos: 1 << 30,
                roll_shear_a: shear_a,
                roll_shear_b: shear_b,
            };
            for (cx_cells, cz_cells) in [(-8i64, 28i64), (0, 28), (8, 28), (-5, 34), (5, 34)] {
                let cx = cx_cells << 19;
                let cz = cz_cells << 19;
                let cy = ground - cam_alt;
                let (screen_x8, screen_y8, _) = oracle_project_camera_point(&pcam, (cx, cy, cz));
                let screen_x = screen_x8 >> 8;
                let base_row = screen_y8 >> 8;
                if !(1..frame_w - 1).contains(&screen_x) || !(0..frame_h).contains(&base_row) {
                    continue;
                }
                let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
                let mut contact_row = None;
                for row in 0..frame_h as usize {
                    let d = frame.depth[row * frame_w as usize + screen_x as usize];
                    if d != u32::MAX && d <= depth_key {
                        contact_row = Some(row as i64);
                        break;
                    }
                }
                let contact = contact_row.expect("pitched/banked terrain ray must reach object depth");
                probes += 1;
                assert!(
                    (contact - base_row).abs() <= 3,
                    "pitch {pitch:#x} probe ({cx_cells},{cz_cells}): terrain contact row {contact} \
                     vs object base row {base_row} at col {screen_x}"
                );
            }
        }
        assert!(probes >= 8, "too few pitched/banked probes landed on screen: {probes}");
    }

    #[test]
    fn banked_object_tracks_direct_roll_terrain_projection() {
        // The roll transform is consumed inside both projections now, not by
        // a framebuffer warp afterward. A ground point must therefore occupy
        // the same banked screen position in the voxel depth buffer and in
        // the oracle polygon projection chain.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let ground = 10i64 << 17;
        let cam_alt = ground + (9i64 << 17);
        let horizon = 24i32;
        let roll = 0x1000_0000u32; // 22.5 degrees
        let vcam = Camera {
            x: 32i64 << 19,
            z: 32i64 << 19,
            alt: cam_alt,
            angle: 0,
            roll,
            horizon,
        };
        let mut frame = Frame::new(64, 48);
        let params = RenderParams::default();
        render(&mut frame, &terrain, &vcam, &params);

        let (kx, ky, shear_a, shear_b) = rolled_projection_coefficients(64, 48, roll);
        let pcam = PolyCamera {
            x: 32i64 << 19,
            y: cam_alt,
            z: 32i64 << 19,
            yaw: 0,
            object_lighting: None,
            kx,
            ky,
            center_x8: 64 * 128,
            center_y8: (horizon as i64) << 8,
            shear_pivot_y8: 48 * 128,
            depth_scale: crate::camera::object_depth_scale_normalized(64, 48, 1, 4, 0),
            pitch_roll_cos: roll_cos30(roll),
            roll_shear_a: shear_a,
            roll_shear_b: shear_b,
        };
        let cz = 20i64 << 19;
        let cx = 10i64 << 19;
        let cy = ground - cam_alt;
        let xraw = (pcam.kx * cx) / cz;
        let yr = (pcam.ky * cy) / cz;
        let pitch_displacement8 = ((pcam.center_y8 - 48 * 128) * pcam.pitch_roll_cos) >> 30;
        let ybase = yr + pitch_displacement8 + projection_shear_term(pcam.roll_shear_a, xraw);
        let screen_x8 = pcam.center_x8 + xraw - projection_shear_term(pcam.roll_shear_b, ybase);
        let screen_x = screen_x8 >> 8;
        let base_row = (48 * 128 + ybase) >> 8;
        assert!((8..56).contains(&screen_x), "banked probe column {screen_x} must remain on-screen");
        let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
        let mut contact_row = None;
        for row in 0..48usize {
            let d = frame.depth[row * 64 + screen_x as usize];
            if d != u32::MAX && d <= depth_key {
                contact_row = Some(row as i64);
                break;
            }
        }
        let contact = contact_row.expect("banked terrain ray must reach object depth");
        assert!(
            (contact - base_row).abs() <= 2,
            "banked terrain contact row {contact} vs object base row {base_row} at col {screen_x}"
        );
    }

    #[test]
    fn aperture_extension_rows_continue_object_terrain_projection() {
        // A transparent lower cockpit opening must continue the same pilot-eye
        // scanline fan. Place flat-ground contacts in rows below the unextended
        // aperture and compare the terrain depth frontier with the polygon
        // projection at zero and nonzero roll.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let ground = 10i64 << 17;
        let frame_w = 160i64;
        let frame_h = 120i64;
        let optical_h = 90i64;
        let horizon = optical_h as i32 / 2;
        let cam_x = 32i64 << 19;
        let cam_z = 32i64 << 19;
        let cam_alt = ground + (9i64 << 17);
        let mut extension_probes = 0usize;
        for roll in [0u32, 0x1000_0000, 0u32.wrapping_sub(0x1000_0000)] {
            let mut frame = Frame::new(frame_w as usize, frame_h as usize);
            let vcam = Camera {
                x: cam_x,
                z: cam_z,
                alt: cam_alt,
                angle: 0,
                roll,
                horizon,
            };
            let params = RenderParams {
                viewport_width: frame_w,
                viewport_height: frame_h,
                optical_viewport_height: optical_h,
                ..RenderParams::default()
            };
            render(&mut frame, &terrain, &vcam, &params);
            let (kx, ky, shear_a, shear_b) =
                rolled_projection_coefficients(frame_w, frame_h, roll);
            let pcam = PolyCamera {
                x: cam_x,
                y: cam_alt,
                z: cam_z,
                yaw: 0,
                object_lighting: None,
                kx,
                ky,
                center_x8: frame_w * 128,
                center_y8: (horizon as i64) << 8,
                shear_pivot_y8: (horizon as i64) << 8,
                depth_scale: crate::camera::object_depth_scale_normalized(
                    frame_w, frame_h, 1, 4, roll,
                ),
                pitch_roll_cos: 1 << 30,
                roll_shear_a: shear_a,
                roll_shear_b: shear_b,
            };
            for (cx_cells, cz_cells) in [(0i64, 3i64), (4, 4), (-4, 5), (2, 3), (-2, 4)] {
                let cx = cx_cells << 19;
                let cz = cz_cells << 19;
                let cy = ground - cam_alt;
                let (screen_x8, screen_y8, _) = oracle_project_camera_point(&pcam, (cx, cy, cz));
                let screen_x = screen_x8 >> 8;
                let base_row = screen_y8 >> 8;
                if !(1..frame_w - 1).contains(&screen_x) || !(optical_h..frame_h).contains(&base_row) {
                    continue;
                }
                extension_probes += 1;
                let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
                let mut contact_row = None;
                for row in 0..frame_h as usize {
                    let d = frame.depth[row * frame_w as usize + screen_x as usize];
                    if d != u32::MAX && d <= depth_key {
                        contact_row = Some(row as i64);
                        break;
                    }
                }
                let contact = contact_row.expect("extension terrain ray must reach object depth");
                assert!(
                    (contact - base_row).abs() <= 3,
                    "roll {roll:#x} probe ({cx_cells},{cz_cells}): extension terrain contact row {contact} \
                     vs object base row {base_row} at col {screen_x}"
                );
            }
        }
        assert!(
            extension_probes >= 6,
            "too few probes landed in the aperture extension: {extension_probes}"
        );
    }

    fn assert_aperture_extension_preserves_terrain_overlap(roll: u32) {
        // Chin-window cockpit layouts extend only the clipping aperture. The
        // pilot-eye center and therefore the terrain/object registration in
        // the original aperture must remain unchanged under bank.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|i| (20 + ((i % size) as i32) * 2).clamp(20, 140) as u8)
            .collect();
        let colors: Vec<u8> = (0..size * size)
            .map(|i| if (i % size) % 4 < 2 { 3 } else { 80 })
            .collect();
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let frame_w = 64i64;
        let frame_h = 63i64;
        let optical_h = 48i64;
        let horizon = 24i32;
        let target_cell_x = 42i64;
        let target_cell_z = 12i64;
        let ground = heights[(target_cell_z as usize) * size + target_cell_x as usize] as i64;
        let ground_world = ground << 17;
        let cam_x = 32i64 << 19;
        let cam_z = 32i64 << 19;
        let cam_alt = ground_world + (9i64 << 17);

        let (kx, ky, shear_a, shear_b) =
            rolled_projection_coefficients(frame_w, frame_h, roll);
        let pcam = PolyCamera {
            x: cam_x,
            y: cam_alt,
            z: cam_z,
            yaw: 0,
            object_lighting: None,
            kx,
            ky,
            center_x8: frame_w * 128,
            center_y8: (horizon as i64) << 8,
            shear_pivot_y8: (horizon as i64) << 8,
            depth_scale: crate::camera::object_depth_scale_normalized(
                frame_w, frame_h, 1, 4, 0,
            ),
            pitch_roll_cos: roll_cos30(roll),
            roll_shear_a: shear_a,
            roll_shear_b: shear_b,
        };
        let cx = 10i64 << 19;
        let cz = 20i64 << 19;
        let cy = ground_world - cam_alt;
        let xraw = (pcam.kx * cx) / cz;
        let yr = (pcam.ky * cy) / cz;
        let ybase = yr + projection_shear_term(pcam.roll_shear_a, xraw);
        let screen_x8 =
            pcam.center_x8 + xraw - projection_shear_term(pcam.roll_shear_b, ybase);
        let screen_x = screen_x8 >> 8;
        let base_row = (pcam.shear_pivot_y8 + ybase) >> 8;
        assert!(
            (2..frame_w - 2).contains(&screen_x) && (2..optical_h - 2).contains(&base_row),
            "probe must land inside the unextended aperture: col {screen_x}, row {base_row}"
        );
        let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
        let mut contacts = Vec::new();
        let mut frames = Vec::new();
        for viewport_height in [optical_h, frame_h] {
            let mut frame = Frame::new(frame_w as usize, frame_h as usize);
            let vcam = Camera {
                x: cam_x,
                z: cam_z,
                alt: cam_alt,
                angle: 0,
                roll,
                horizon,
            };
            let params = RenderParams {
                viewport_width: frame_w,
                viewport_height,
                optical_viewport_height: optical_h,
                ..RenderParams::default()
            };
            render(&mut frame, &terrain, &vcam, &params);
            let mut contact_row = None;
            for row in 0..optical_h as usize {
                let d = frame.depth[row * frame_w as usize + screen_x as usize];
                if d != u32::MAX && d <= depth_key {
                    contact_row = Some(row as i64);
                    break;
                }
            }
            contacts.push(
                contact_row.expect("terrain must reach the probe depth in the overlap"),
            );
            frames.push(frame);
        }
        let extension_depth_writes = frames[1].depth[optical_h as usize * frame_w as usize..]
            .iter()
            .filter(|&&depth| depth != u32::MAX)
            .count();
        assert!(
            extension_depth_writes > 0,
            "extended aperture must still expose terrain below the optical aperture"
        );
        let overlap_len = optical_h as usize * frame_w as usize;
        let pixel_diffs = frames[0].pixels[..overlap_len]
            .iter()
            .zip(&frames[1].pixels[..overlap_len])
            .filter(|(a, b)| a != b)
            .count();
        let mut depth_diffs = 0usize;
        let mut max_depth_delta = 0u32;
        for (&a, &b) in frames[0].depth[..overlap_len]
            .iter()
            .zip(&frames[1].depth[..overlap_len])
        {
            if a != b {
                depth_diffs += 1;
                if a != u32::MAX && b != u32::MAX {
                    max_depth_delta = max_depth_delta.max(a.abs_diff(b));
                }
            }
        }
        let unextended = contacts[0];
        let extended = contacts[1];
        assert!(
            max_depth_delta <= 0x200,
            "banked overlap depth moved by at most {max_depth_delta:#x} \
             (contacts {unextended}/{extended}, object base row {base_row}, col {screen_x})"
        );
        assert!(
            pixel_diffs <= 32,
            "banked terrain stripes moved in {pixel_diffs}/{overlap_len} overlap pixels \
             (depth diffs {depth_diffs}, max depth delta {max_depth_delta:#x}, \
             contacts {unextended}/{extended}, object base row {base_row}, col {screen_x})"
        );
        assert!(
            (extended - unextended).abs() <= 2,
            "banked overlap moved when the aperture extended: {unextended} vs {extended} \
             (object base row {base_row}, col {screen_x})"
        );
        assert!(
            (unextended - base_row).abs() <= 4 && (extended - base_row).abs() <= 4,
            "terrain contact rows {unextended}/{extended} vs object base row {base_row}"
        );
    }

    #[test]
    fn aperture_extension_preserves_terrain_overlap_across_roll() {
        assert_aperture_extension_preserves_terrain_overlap(0);
        assert_aperture_extension_preserves_terrain_overlap(0x0800_0000);
        assert_aperture_extension_preserves_terrain_overlap(0u32.wrapping_sub(0x0800_0000));
        assert_aperture_extension_preserves_terrain_overlap(0x1000_0000);
        assert_aperture_extension_preserves_terrain_overlap(0u32.wrapping_sub(0x1000_0000));
        assert_aperture_extension_preserves_terrain_overlap(0x1800_0000);
        assert_aperture_extension_preserves_terrain_overlap(0u32.wrapping_sub(0x1800_0000));
    }

    #[test]
    fn roll_yaw_sweep_object_bases_track_sloped_terrain() {
        // Combined angular-velocity coherence probe: roll makes the vertical
        // screen coordinate depend on lateral camera position, while yaw
        // rotates the terrain slope through that lateral axis. A ground point
        // must therefore agree between the inverse-seeded terrain marcher and
        // the forward oracle polygon projection across the combined sweep.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights: Vec<u8> = (0..size * size)
            .map(|i| {
                let x = (i % size) as i32;
                let z = (i / size) as i32;
                (30 + x / 4 - z / 6).clamp(8, 48) as u8
            })
            .collect();
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        // Keep the level reference off the viewport center: real camera pitch
        // makes this displacement nonzero, and the byte-decoded roll chain
        // scales that displacement with the vertical focal term.
        let horizon = 10i32;
        let frame_w = 64i64;
        let frame_h = 48i64;
        let cam_alt = 56i64 << 17;
        let cam_x = 32i64 << 19;
        let cam_z = 32i64 << 19;
        let params = RenderParams {
            object_fog_distance_cells: 80,
            ..RenderParams::default()
        };
        let mut worst = 0i64;
        let mut cases = 0usize;
        for &yaw in &[0u32, 0x1000_0000, 0x2000_0000, 0u32.wrapping_sub(0x1000_0000)] {
            let syaw = crate::voxel::sin32(yaw) as f64 / (1i64 << 30) as f64;
            let cyaw = crate::voxel::cos32(yaw) as f64 / (1i64 << 30) as f64;
            for &roll in &[0x1000_0000u32, 0x2000_0000, 0u32.wrapping_sub(0x2000_0000)] {
                let mut frame = Frame::new(frame_w as usize, frame_h as usize);
                let vcam = Camera { x: cam_x, z: cam_z, alt: cam_alt, angle: yaw, roll, horizon };
                render(&mut frame, &terrain, &vcam, &params);
                let (kx, ky, shear_a, shear_b) = rolled_projection_coefficients(frame_w, frame_h, roll);
                let pcam = PolyCamera {
                    x: cam_x,
                    y: cam_alt,
                    z: cam_z,
                    yaw,
                    object_lighting: None,
                    kx,
                    ky,
                    center_x8: frame_w * 128,
                    center_y8: (horizon as i64) << 8,
                    shear_pivot_y8: frame_h * 128,
                    depth_scale: crate::camera::object_depth_scale_normalized(64, 48, 1, 4, 0),
                    pitch_roll_cos: roll_cos30(roll),
                    roll_shear_a: shear_a,
                    roll_shear_b: shear_b,
                };
                for (cx_cells, cz_cells) in [(4i64, 18i64), (-5, 22), (7, 26)] {
                    // Camera-space to world inverse of the byte-verified
                    // orthonormal yaw basis. Place the probe at a cell center
                    // so integer cell-boundary rounding is not part of the test.
                    let dx_cells = cx_cells as f64 * cyaw - cz_cells as f64 * syaw;
                    let dz_cells = -cx_cells as f64 * syaw - cz_cells as f64 * cyaw;
                    let wx_cell = 32.0 + dx_cells;
                    let wz_cell = 32.0 + dz_cells;
                    let cell_x = wx_cell.floor() as i32;
                    let cell_z = wz_cell.floor() as i32;
                    if !(1..63).contains(&cell_x) || !(1..63).contains(&cell_z) {
                        continue;
                    }
                    let ground = heights[(cell_z as usize) * size + cell_x as usize] as i64;
                    let ground_world = ground << 17;
                    // Use the continuous camera-space probe for the oracle
                    // projection. The cell-quantized ground height introduces
                    // a small tolerance, but renderer disagreement is systematic.
                    let cx = cx_cells << 19;
                    let cz = cz_cells << 19;
                    let cy = ground_world - cam_alt;
                    let xraw = (pcam.kx * cx) / cz;
                    let yr = (pcam.ky * cy) / cz;
                    let pitch_displacement8 = ((pcam.center_y8 - frame_h * 128) * pcam.pitch_roll_cos) >> 30;
                    let ybase = yr + pitch_displacement8 + projection_shear_term(pcam.roll_shear_a, xraw);
                    let screen_x8 = pcam.center_x8 + xraw - projection_shear_term(pcam.roll_shear_b, ybase);
                    let screen_x = screen_x8 >> 8;
                    let base_row = (frame_h * 128 + ybase) >> 8;
                    if !(1..frame_w - 1).contains(&screen_x) || !(0..frame_h).contains(&base_row) {
                        continue;
                    }
                    let depth_key = (cz >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
                    let mut contact_row = None;
                    for row in 0..frame_h as usize {
                        let d = frame.depth[row * frame_w as usize + screen_x as usize];
                        if d != u32::MAX && d <= depth_key {
                            contact_row = Some(row as i64);
                            break;
                        }
                    }
                    if let Some(contact) = contact_row {
                        let err = (contact - base_row).abs();
                        worst = worst.max(err);
                        cases += 1;
                        assert!(
                            err <= 4,
                            "yaw {yaw:#x} roll {roll:#x} probe ({cx_cells},{cz_cells}): \
                             terrain contact row {contact} vs object base row {base_row} at col {screen_x}"
                        );
                    }
                }
            }
        }
        assert!(cases >= 12, "too few combined-angle probes landed on screen: {cases}");
        assert!(worst <= 4, "worst combined-angle contact error {worst}");
    }

    #[test]
    fn offcenter_object_tracks_planar_terrain_projection() {
        // Regression probe for the remaining distant-object shift: screen
        // columns are tangent-linear pinhole positions, not equal-angle ray
        // directions. At 64 px width and the default 90° field, a point
        // 10 cells right and 20 cells forward projects exactly 16 px right
        // of center. The old equiangular terrain ray at that column used
        // tan(22.5°) rather than the required tangent 0.5.
        use crate::voxel::{render, Camera, RenderParams};
        use crate::Terrain;
        let size = 64usize;
        let heights = vec![10u8; size * size];
        let colors = vec![3u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = Terrain::from_oracle_maps(size, &heights, &colors, &characters, 20);
        let ground = 10i64 << 17;
        let cam_alt = ground + (9i64 << 17);
        let horizon = 24i32;
        let vcam = Camera {
            x: 32i64 << 19,
            z: 32i64 << 19,
            alt: cam_alt,
            angle: 0,
            roll: 0,
            horizon,
        };
        let mut frame = Frame::new(64, 48);
        let params = RenderParams::default();
        render(&mut frame, &terrain, &vcam, &params);

        // Asymmetric landmark geometry: ten cells right of the camera and
        // twenty cells along oracle forward (negative z at yaw zero). A
        // mirror-reversed screen-x convention would place this landmark on
        // the left half instead of column 48.
        let obj_x = (32i64 + 10) << 19;
        let obj_z = (32i64 - 20) << 19;
        let (kx, ky) = projection_coefficients(64, 48);
        let pcam = PolyCamera {
            x: 32i64 << 19,
            y: cam_alt,
            z: 32i64 << 19,
            yaw: 0,
            object_lighting: None,
            kx,
            ky,
            center_x8: 64 * 128,
            center_y8: (horizon as i64) << 8,
            shear_pivot_y8: 48 * 128,
            depth_scale: crate::camera::object_depth_scale_normalized(64, 48, 1, 4, 0),
            pitch_roll_cos: 1 << 30,
            roll_shear_a: 0,
            roll_shear_b: 0,
        };
        let cx = obj_x - pcam.x;
        let cz = pcam.z - obj_z; // oracle yaw-zero depth is -dz
        let screen_x = (pcam.center_x8 + (pcam.kx * cx) / cz) >> 8;
        assert_eq!(screen_x, 48, "test geometry must land on the intended off-center column");
        let base_row = (pcam.center_y8 + (pcam.ky * (ground - cam_alt)) / cz) >> 8;
        let depth_key = ((20i64 << 19) >> crate::voxel::OBJECT_DEPTH_SHIFT) as u32;
        let mut contact_row = None;
        for row in 0..48usize {
            let d = frame.depth[row * 64 + screen_x as usize];
            if d != u32::MAX && d <= depth_key {
                contact_row = Some(row as i64);
                break;
            }
        }
        let contact = contact_row.expect("planar terrain ray must reach object depth");
        assert!(
            (contact - base_row).abs() <= 2,
            "off-center terrain contact row {contact} vs object base row {base_row}"
        );
    }

    #[test]
    fn yaw_rotates_positive_longitudinal_onto_byte_verified_aft_axis() {
        // Byte-verified ground-plane convention: positive longitudinal/aft is
        // (sin yaw, cos yaw). A native positive-z model vector must rotate
        // toward +x at a quarter turn of yaw - sin(quarter) positive. The
        // transposed sign structure previously used here rotated it toward
        // −x, mirroring every heading.
        let unit = 1i64 << 30;
        let trig = [[(false, 0, 0), (false, 0, 0), (true, cos32_pub(0x4000_0000), sin32_pub(0x4000_0000))]];
        let (x, z, _y) = rotate_entry_stack(0, unit, 0, &trig);
        assert!(x > unit / 2, "positive longitudinal must rotate toward +x at quarter yaw, x={x:#x} z={z:#x}");
        assert!(z.abs() < unit / 2, "z residual: {z:#x}");
    }

    fn cos32_pub(angle: u32) -> i64 {
        crate::voxel_cos(angle)
    }

    fn sin32_pub(angle: u32) -> i64 {
        crate::voxel_sin(angle)
    }

    fn one_texel_model(flags: u16, texel: u8) -> Model {
        let mut model = test_model();
        model.faces[0].texture = "TEST.PCX".to_string();
        model.faces[0].flags = flags;
        model.faces[0].texture_pixels = Some(vec![texel]);
        model.faces[0].texture_width = 1;
        model.faces[0].texture_height = 1;
        model
    }

    fn render_test_model(frame: &mut Frame, model: &Model, fog: Option<(&[u8], u8)>) {
        let cam = test_cam(64, 48, 24);
        let inst = Instance { model, x: 0, y: 0, z: -(4 << 19), yaw: 0 };
        render_instance_pose_fogged(
            frame,
            &inst,
            &cam,
            crate::voxel_sin,
            crate::voxel_cos,
            &[0; 8],
            0,
            0,
            fog,
        );
    }

    #[test]
    fn hicolor_texture_is_shade_filter_not_color_or_depth() {
        let model = one_texel_model(0x80, 0x10);
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(200);
        let mut shade = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                shade[row * 256 + color] = if row == 0x20 { color as u8 } else { (color / 2) as u8 };
            }
        }
        frame.shade_table = Some(std::sync::Arc::new(shade));
        render_test_model(&mut frame, &model, None);
        let filtered = frame.pixels.iter().filter(|&&p| p == 100).count();
        assert!(filtered > 8, "filter row must halve covered background pixels, got {filtered}");
        assert!(frame.depth.iter().all(|&d| d == u32::MAX), "hi-color filler must not write depth");
    }

    #[test]
    fn hicolor_identity_row_leaves_framebuffer_unchanged() {
        let model = one_texel_model(0x80, 0x20);
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(200);
        let mut shade = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                shade[row * 256 + color] = if row == 0x20 { color as u8 } else { (color / 2) as u8 };
            }
        }
        frame.shade_table = Some(std::sync::Arc::new(shade));
        render_test_model(&mut frame, &model, None);
        assert!(frame.pixels.iter().all(|&p| p == 200), "row 0x20 is the identity filter");
    }

    #[test]
    fn deferred_blend_uses_nested_palette_pair_equations_without_depth_write() {
        for (flags, expected) in [(0x400u16, 70u8), (0x200, 85), (0x600, 55)] {
            let model = one_texel_model(flags, 100);
            let mut frame = Frame::new(64, 48);
            frame.pixels.fill(40);
            // Deliberately simple exact integer mix: B(s,d)=(s+d)/2.
            // Nested applications then produce the documented class weights.
            let mut blend = vec![0u8; 256 * 256];
            for source in 0..256usize {
                for old in 0..256usize {
                    blend[source * 256 + old] = ((source + old) / 2) as u8;
                }
            }
            frame.blend_table = Some(std::sync::Arc::new(blend));
            render_test_model(&mut frame, &model, None);
            let count = frame.pixels.iter().filter(|&&p| p == expected).count();
            assert!(count > 8, "flags {flags:#x}: expected {expected}, got {count} px");
            assert!(frame.depth.iter().all(|&d| d == u32::MAX), "deferred fillers must not write depth");
        }
    }

    #[test]
    fn invisible_zero_mode_100_combination_draws_nothing() {
        let model = one_texel_model(0x100, 100);
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(40);
        // The byte-exact invisible placeholder is class 0x100 with face mode
        // byte (+0x0f in the oracle record) equal to 0x80.
        let mut model = model;
        model.faces[0].transparency_key = 0x80;
        render_test_model(&mut frame, &model, None);
        assert!(frame.pixels.iter().all(|&p| p == 40));
    }

    #[test]
    fn tiny_opaque_triangle_plots_edge_midpoint_without_depth_write() {
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(7);
        // 160/256-pixel edges give oracle cross area 0x32, inside the hard-coded
        // point-plot band 0x21..0x7f. Coordinates are oracle 8.8 screen fixed point.
        let q = |whole: i64, frac256: i64| whole * 256 + frac256;
        fill_triangle(
            &mut frame,
            [q(10, 48), q(10, 208), q(10, 48)],
            [q(20, 48), q(20, 48), q(20, 208)],
            [1 << 20; 3],
            [(0, 0); 3],
            42,
            None,
            1,
            0x40,
            None,
            None,
        );
        assert_eq!(frame.pixels[20 * 64 + 10], 42);
        assert_eq!(frame.pixels.iter().filter(|&&p| p == 42).count(), 1);
        assert!(frame.depth.iter().all(|&d| d == u32::MAX), "tiny point plots must not write depth");
    }

    #[test]
    fn raster_area_above_point_band_scanlines_instead_of_collapsing() {
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(7);
        // This 3×3-pixel right triangle is far above the hard-coded 0x80 point
        // boundary. The quality-table 0x800 value is a textured-fill detail
        // threshold, not a point-collapse threshold, so scan conversion must run.
        fill_triangle(
            &mut frame,
            [10 * 256, 13 * 256, 10 * 256],
            [20 * 256, 20 * 256, 23 * 256],
            [1 << 20; 3],
            [(0, 0); 3],
            42,
            None,
            1,
            0x40,
            None,
            None,
        );
        assert_eq!(frame.pixels[20 * 64 + 10], 42);
        assert!(frame.pixels.iter().filter(|&&p| p == 42).count() > 1);
    }

    #[test]
    fn point_band_textured_triangle_honors_zero_keyed_center_texel() {
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(7);
        let texture = vec![0u8; 4];
        let q = |whole: i64, frac256: i64| whole * 256 + frac256;
        fill_triangle(
            &mut frame,
            [q(10, 48), q(10, 208), q(10, 48)],
            [q(20, 48), q(20, 48), q(20, 208)],
            [1 << 20; 3],
            [(0, 0); 3],
            42,
            Some((texture.as_slice(), 2, 2, 0)),
            1,
            0x48,
            None,
            None,
        );
        assert!(frame.pixels.iter().all(|&p| p == 7), "zero tiny center texel remains a hole");
    }

    #[test]
    fn oracle_quality_constants_match_detail_row_one() {
        // WC3.EXE quality tables at DAT_0042456c/78/84/90 are three-dword
        // rows [quality0, quality1, quality2]:
        // [0x80000,0x60000,0x40000], [0x1800,0xc00,0x800], [2,3,4], [3,4,4].
        // The capture profile uses quality index 1.
        assert_eq!(OBJECT_AREA_SUBDIVIDE_THRESHOLD, 0x6_0000);
        assert_eq!(OBJECT_MIP_FLAT_THRESHOLD, 0xc00);
        assert_eq!(OBJECT_SUBDIVISION_DEPTH_SHIFT, 3);
        assert_eq!(OBJECT_SUBDIVISION_DEPTH_CAP, 4);
    }

    #[test]
    fn texture_index_shift_counts_use_x86_five_bit_mask() {
        // For a zero-log2 texture dimension the oracle forms shift count
        // `32 - log2`; x86 masks that count to zero rather than shifting the
        // operand away. This edge is visible to corrupt/outermost mip cases
        // and must not depend on Rust's release-mode shift lowering.
        assert_eq!(x86_shr32(0x8000_0000, 32), 0x8000_0000);
        assert_eq!(x86_shl32(1, 32), 1);
        assert_eq!(oracle_texture_index(0x8000, 0, 0, 0, false), 0x8000_0000);
        assert_eq!(shrd_pair_i32(-1, 1, 32), -1);
    }

    fn emitter_probe_vertex(x8: i64, y8: i64, camz: i64, uv: (i64, i64), shade: u32) -> OracleTriVertex {
        OracleTriVertex {
            cam: (0, 0, camz),
            screen: (x8, y8, camz),
            uv,
            shade,
        }
    }

    #[test]
    fn tiny_point_depth_key_ignores_0x800_minimum_substitution() {
        let q = |whole: i64, frac256: i64| whole * 256 + frac256;
        let vertices = [
            emitter_probe_vertex(q(10, 48), q(20, 48), 100, (0, 0), 0),
            emitter_probe_vertex(q(10, 208), q(20, 48), 110, (0, 0), 0),
            emitter_probe_vertex(q(10, 48), q(20, 208), 120, (0, 0), 0),
        ];
        // Half-scale keys: camz sum 330 -> 165, while the erroneous 0x0800
        // minimum-z source 3*100 -> 150. A depth value of 160 therefore
        // occludes only the oracle-correct sum key.
        let mut frame = Frame::new(64, 48);
        let point_index = 20 * 64 + 10;
        frame.depth[point_index] = 160;
        emit_oracle_leaf(&mut frame, &vertices, 0x32, 42, None, 0x840, 0x8000_0000, None);
        assert_eq!(frame.pixels[point_index], 0, "0x800 minimum key must not make the tiny point visible");
        frame.depth[point_index] = 166;
        emit_oracle_leaf(&mut frame, &vertices, 0x32, 42, None, 0x840, 0x8000_0000, None);
        assert_eq!(frame.pixels[point_index], 42, "sum key 165 is nearer than depth 166");
    }

    fn row_filter_shade_table() -> Vec<u8> {
        let mut shade = vec![0u8; 64 * 256];
        for row in 0..64usize {
            for color in 0..256usize {
                shade[row * 256 + color] = if row == 0x20 { color as u8 } else { (color / 2) as u8 };
            }
        }
        shade
    }

    #[test]
    fn mid_size_untextured_triangle_flattens_gouraud() {
        // Corner rows 20/0/0 produce the oracle weighted flat row
        // `(2*20+0+0)/4 = 10`. Without the mid-size flattening reduction,
        // screen interpolation emits rows other than 10 near the bright corner.
        let vertices = [
            emitter_probe_vertex(10 * 256, 10 * 256, 100, (0, 0), 20 << 8),
            emitter_probe_vertex(18 * 256, 10 * 256, 100, (0, 0), 0),
            emitter_probe_vertex(10 * 256, 18 * 256, 100, (0, 0), 0),
        ];
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(7);
        let mut shade = vec![50u8; 64 * 256];
        for color in 0..256usize {
            shade[10 * 256 + color] = 99;
        }
        frame.shade_table = Some(std::sync::Arc::new(shade));
        emit_oracle_leaf(&mut frame, &vertices, 0x100, 42, None, 0x40, 0, None);
        let painted = frame.pixels.iter().copied().filter(|&p| p != 7).collect::<Vec<_>>();
        assert!(painted.len() > 8, "probe triangle must cover scanline pixels, got {}", painted.len());
        assert!(painted.iter().all(|&p| p == 99), "all mid-size pixels must use flat row 10: {painted:?}");
    }

    #[test]
    fn mid_size_hicolor_triangle_remains_flat_filter_without_depth_write() {
        let texel = [0x10u8];
        let vertices = [
            emitter_probe_vertex(10 * 256, 10 * 256, 100, (0, 0), 0),
            emitter_probe_vertex(18 * 256, 10 * 256, 100, (0, 0), 0),
            emitter_probe_vertex(10 * 256, 18 * 256, 100, (0, 0), 0),
        ];
        let mut frame = Frame::new(64, 48);
        frame.pixels.fill(200);
        frame.shade_table = Some(std::sync::Arc::new(row_filter_shade_table()));
        emit_oracle_leaf(
            &mut frame,
            &vertices,
            0x100,
            42,
            Some((texel.as_slice(), 1, 1, 0)),
            0xc8,
            0,
            None,
        );
        let filtered = frame.pixels.iter().filter(|&&p| p == 100).count();
        assert!(filtered > 8, "mid-size hi-color must filter background through row 0x10, got {filtered}");
        assert!(!frame.pixels.iter().any(|&p| p == 42), "hi-color reduction must not become a solid color fill");
        assert!(frame.depth.iter().all(|&d| d == u32::MAX), "hi-color filter must not write depth");
    }

    #[test]
    fn deferred_sort_uses_raw_camz_sum_not_scaled_or_minimum_key() {
        let mut model = test_model();
        model.faces.push(Face {
            texture: String::new(),
            tex_wlog2: 0,
            tex_hlog2: 0,
            transparency_key: 0,
            rgb: [0; 3],
            specular_enable: 0,
            specular_cache_index: 0,
            flags: 0xc00,
            flat_color: 42,
            texture_pixels: None,
            texture_width: 0,
            texture_height: 0,
            anim_frames: 0,
            anim_register: 0,
        });
        model.vertices.extend([
            Vertex { x: 0, y: 0, z: 0, u: 0, v: 0 },
            Vertex { x: 0, y: 0, z: 0, u: 0, v: 0 },
            Vertex { x: 0, y: 0, z: 0, u: 0, v: 0 },
        ]);
        model.triangles.push(Triangle { flags: 0, face: 1, verts: [3, 4, 5], normals: [0, 0, 0] });
        let screen = [
            (0, 0, 100), (0, 0, 200), (0, 0, 50), // triangle 0 raw sum 350
            (0, 0, 10), (0, 0, 10), (0, 0, 500),  // triangle 1 raw sum 520, min*3 only 30
        ];
        assert_eq!(deferred_sort_key(0, &Instance { model: &model, x: 0, y: 0, z: 0, yaw: 0 }, &screen), 350);
        assert_eq!(deferred_sort_key(1, &Instance { model: &model, x: 0, y: 0, z: 0, yaw: 0 }, &screen), 520);
        let inst = Instance { model: &model, x: 0, y: 0, z: 0, yaw: 0 };
        let mut deferred = vec![0usize, 1];
        shell_sort_deferred(&mut deferred, |ti| deferred_sort_key(ti, &inst, &screen));
        assert_eq!(deferred, vec![1, 0], "larger raw signed camz sum is farther and must draw first");
    }

    #[test]
    fn clipped_triangle_uses_emitter_mip_flat_reduction() {
        // One behind-near corner produces a clipped fan whose textured triangles
        // land in the mid-size quality band. The oracle emitter reduces each to
        // one representative texel; the former direct fan fill interpolated the
        // texture and produced both texels. Projection ratios are deliberately
        // nonuniform so near-plane intersections are distinct screen vertices.
        let mut model = test_model();
        model.faces[0].flags = 0x48;
        model.faces[0].texture_pixels = Some(vec![90, 91]);
        model.faces[0].texture_width = 2;
        model.faces[0].texture_height = 1;
        model.vertices[0].u = 0;
        model.vertices[0].v = 0;
        model.vertices[1].u = 0;
        model.vertices[1].v = 0;
        model.vertices[2].u = 0x1_0000;
        model.vertices[2].v = 0;
        let inst = Instance { model: &model, x: 0, y: 0, z: 0, yaw: 0 };
        let screen = [
            (-40_000, 0, NEAR / 2),
            (-60_000, 0, NEAR * 2),
            (70_000, 70_000, NEAR * 2),
        ];
        let cam = test_cam(64, 48, 24);
        let mut frame = Frame::new(64, 48);
        draw_triangle(0, &mut frame, &inst, &cam, &screen, &[0; 8], None, None);
        let painted = frame
            .pixels
            .iter()
            .copied()
            .filter(|&p| p == 90 || p == 91)
            .collect::<Vec<_>>();
        assert!(painted.len() > 4, "clipped textured probe must paint pixels, got {}", painted.len());
        assert!(
            painted.iter().all(|&p| p == painted[0]),
            "emitter mip-flat reduction must make the clipped output uniform, got {painted:?}"
        );
    }

    #[test]
    fn real_airboom_renders() {
        let pff = std::path::Path::new("../../game/install/Cgold.pff");
        if !pff.exists() {
            return;
        }
        let file = std::fs::File::open(pff).unwrap();
        let mut pff = cg_asset::pff::Pff::open(file).unwrap();
        let mut model = None;
        for name in ["AIRBOOM", "AIRBOOM.3DO", "AIRBOOM_H"] {
            if let Ok(Some(raw)) = pff.extract(name) {
                model = Some(cg_asset::three_do::parse(&raw).unwrap());
                break;
            }
        }
        let Some(model) = model else { return };
        let mut frame = Frame::new(64, 48);
        let cam = test_cam(64, 48, 24);
        let inst = Instance { model: &model, x: 0, y: 0, z: -(4 << 19), yaw: 0 };
        render_instance(&mut frame, &inst, &cam, crate::voxel_sin, crate::voxel_cos);
        // just prove the pipeline executes over real data without panic
    }
}
