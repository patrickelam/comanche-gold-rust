//! Voxel heightfield renderer - canonical software raycaster.
//!
//! Behavioral spec: `docs/specs/voxel-renderer-spec.md`. Decoded semantics honored
//! here:
//!
//! - per-column front-to-back ray march
//! - column fill writes rows in one monotonic bottom-to-top pass per column;
//!   occlusion is implicit (nearer terrain is always written below farther)
//!   with no frontier array
//! - the pixel color is the low byte of the terrain cell dword, written
//!   directly - no per-pixel shading lookup in the fill loop
//! - a per-row 16-bit depth value (march distance high bits) is written
//!   alongside the color
//! - mip level advances with march distance, step sizes doubling
//!
//! The exact projection constants are a spec open item; the projection here
//! is parameterized classic voxel-space geometry, structurally equivalent
//! and tunable to bit-exactness once those constants are pinned.

pub(crate) mod cache;
pub(crate) mod cloud;
pub(crate) mod fog;
pub(crate) mod march;
pub(crate) mod parallel;
pub(crate) mod render;
pub(crate) mod rot;
pub(crate) mod sky;

#[cfg(test)]
mod tests;

pub use cache::{
    invalidate_negative_mip_cache, negative_mip_cache_stats, reset_negative_mip_cache_stats,
};
pub use fog::distance_fog_level_world;
pub use march::{
    march_counters, reset_march_counters, MARCH_COUNTERS, PaddedCounter, ROLL_DIRTY_LANE_TOTAL,
};
pub use render::{
    render, render_full, render_full_profiled, render_full_profiled_with_pre_terrain,
    render_full_serial, render_full_serial_profiled,
};
pub use rot::{
    rotate_crop_frame, rotate_frame, roll_overscan_size, roll_overscan_viewport_geometry,
    shear_roll_forward_point, shear_roll_frame, shear_roll_viewport_into,
};

/// Fixed-point fractional bits for world positions (units of one cell).
pub const POS_FRAC: i32 = 16;
/// Fixed-point unit for positions.
pub const POS_ONE: i64 = 1 << POS_FRAC;

/// Object-coordinate wrap: the oracle stores x/z as signed
/// 32-bit values, while the 1024-cell terrain samples only the low 29 bits.
/// Object-space arithmetic therefore wraps at 2^32 - eight terrain repeat
/// segments - not at the visual terrain period.
pub const OBJECT_WORLD_WRAP: i64 = 1i64 << 32;

/// Canonical signed 32-bit object-coordinate bit pattern in the host's i64
/// representation. This is a no-op for values already in the oracle range;
/// the truncation is the same wrap the oracle gets from dword stores.
#[inline]
pub fn object_position32(value: i64) -> i64 {
    cg_mission::signed_dword(value)
}

/// Signed 32-bit wrapping object-position delta, matching dword subtraction
/// in the oracle's visibility, trigger, and render paths.
#[inline]
pub fn object_delta32(delta: i64) -> i64 {
    cg_mission::signed_dword(delta)
}

/// Camera in world space - the oracle's single shared camera snapshot.
/// Positions are raw world/object units: 2^19 per terrain cell horizontally,
/// and altitude in the same object units the terrain readers produce
/// (`Terrain::height_world` output scale). The polygon renderer consumes
/// the identical unshifted values; the raycaster converts internally.
/// Angles are full-circle = 2^32 (the oracle's wraparound angle convention).
pub struct Camera {
    pub x: i64,
    pub z: i64,
    /// Camera altitude in raw object/world units - never quantized to
    /// elevation bytes, or object/terrain vertical tracking diverges.
    pub alt: i64,
    /// View yaw angle: 0..u32::MAX full circle.
    pub angle: u32,
    /// Camera roll angle in the same full-circle units. Roll is part of the
    /// ray-seed construction, never a post-processed framebuffer warp.
    pub roll: u32,
    /// Screen row of the level reference horizon at zero roll (rows, integer).
    /// Under roll the direct projection shears this reference across columns.
    pub horizon: i32,
}

/// Shared depth-buffer space. Near depth uses the oracle terrain/unit
/// relation: the column filler bits correspond to planar camera depth in
/// 16.16 cell units, so one normalized depth unit is 1/64 of a terrain
/// cell and the u16 range spans 1024 cells. The normalized shared buffer
/// saturates beyond that range rather than reproducing the oracle word
/// wrap; otherwise the unbounded ray-mip horizon can alias in front of
/// near objects.
pub const DEPTH_SHIFT: i32 = 10;

/// Convert a planar camera depth in raw world units (2^19 per cell, the
/// object renderer's camera-space z) into the shared depth space:
/// world units are 8x the 16.16 cell-unit accumulator, so the total shift
/// is 3 + DEPTH_SHIFT.
pub const OBJECT_DEPTH_SHIFT: u32 = 3 + DEPTH_SHIFT as u32;

/// Default-zoom power-of-two object depth scale for the normalized depth
/// space, used when the oracle projection chain degenerates (`S <= 0`).
pub const DEFAULT_OBJECT_DEPTH_SCALE: u32 = u32::MAX / (3 << OBJECT_DEPTH_SHIFT);

/// Render parameters - the tunable projection constants.
pub struct RenderParams {
    /// Oracle terrain-quality scalar DAT_004291b0 - NOT a cell distance.
    /// The per-frame mip0 crossing distance in planar forward-depth cells
    /// derives from this and camera roll; see `mip0_crossing_cells`. The
    /// normal configuration is `(terrain_detail + 2) * 0x2c00` (startup
    /// detail 2 = 0xb000); the narrow target inset scales it by 3/8 with
    /// the oracle's shift-first truncation. Step size doubles per mip.
    /// This is the terrain raycaster's actual range control: every signed
    /// ray-mip transition distance scales linearly with it, so a host
    /// running the non-oracle Enhanced Render Distance preset supplies a
    /// scaled value here rather than touching the unused `max_dist`.
    pub mip_quality: u32,
    /// Stock object-channel distance-fog full-haze distance in terrain
    /// cells. The oracle terrain raycaster has no explicit far-plane
    /// distance - a column ends only when its signed ray-mip counter
    /// reaches the active variant's control limit - so this field is not
    /// consumed by the terrain or cloud passes. Hosts use it as the
    /// reference distance for the object fog row, scaled by the
    /// object-distance preset (see `MissionSession::object_fog_max_dist`).
    pub object_fog_distance_cells: i32,
    /// Oracle angular zoom scalar. With a nonzero denominator this is the
    /// compatibility fraction `fov_num/fov_den` of full circle; with
    /// `fov_den == 0`, nonzero `fov_num` is the exact oracle scalar itself
    /// and `(0, 0)` selects the default quarter-circle scalar. The tangent
    /// half-angle is `(scalar >> 1)`, so focal behavior is cotangent rather
    /// than a linear reciprocal of zoom.
    pub fov_num: u32,
    pub fov_den: u32,
    /// Camera pitch in oracle full-circle angle units. Terrain consumes this
    /// through the independent `CA=(V·sin pitch)/cos pitch` ray-height chain;
    /// it is intentionally not converted through the polygon KY focal.
    pub camera_pitch: u32,
    /// Oracle render viewport in framebuffer pixels (`DAT_004299b8/bc/c0/c4`).
    /// Width or height zero selects the whole frame, preserving the legacy
    /// interface for callers whose frame already is the viewport. The forward
    /// cockpit view is a prominent counterexample: its oracle aperture is
    /// shorter than the framebuffer even though the cockpit art later covers
    /// the lower rows. The origin may be negative when the panel slide moves
    /// the aperture upward.
    pub viewport_x: i64,
    pub viewport_y: i64,
    pub viewport_width: i64,
    pub viewport_height: i64,
    /// Height of the pilot-eye aperture used to center the projection when it
    /// differs from the clipped viewport. Zero selects `viewport_height`,
    /// preserving the oracle's normal identity between clipping and optical
    /// aperture. Custom chin/foot-window presentations set the unextended
    /// aperture height here while `viewport_height` clips the extended rows;
    /// the extension reveals more of the same view instead of moving it.
    pub optical_viewport_height: i64,
    /// Logical output-frame dimensions used by the projection coefficient
    /// chain when they differ from the physical framebuffer allocation.
    /// Zero selects the frame dimensions, preserving the ordinary direct
    /// renderer. CPU Enhanced uses an overscanned physical frame so roll can
    /// be composited afterward; its focal/aspect constants must still be
    /// those of the final output frame, not of the larger scratch allocation.
    pub projection_width: i64,
    pub projection_height: i64,
    /// CPU Enhanced focal precision selector. When true, the width-divided
    /// horizontal tangent quantum is rounded rather than floor-truncated.
    /// This is deliberately a renderer-local boolean rather than a host
    /// presentation-mode type; CPU Original always leaves it false.
    pub enhanced_projection_precision: bool,
    /// Oracle animated cloud-lattice offsets `_DAT_0042cc04/08`, in the
    /// raycaster's shifted world-position units. The runtime cloud upkeep
    /// adds 0x20000 to the x offset once per simulation tick; the z offset
    /// normally remains zero.
    pub cloud_scroll_x: i32,
    pub cloud_scroll_z: i32,
    /// Enhanced-only screen-space LOD control, not an oracle feature.
    /// Zero disables it and keeps the oracle ladder bit-exact. When nonzero
    /// and below `mip_quality`, the negative-mip (sub-cell) ladder truncates
    /// at the distance where mip 0 would begin under this smaller quality
    /// scalar: sub-cell refinement is invisible once a terrain cell subtends
    /// little screen area, so the ray fast-forwards to mip 0 and continues
    /// on the unchanged positive-mip ladder. Nearby terrain keeps the full
    /// negative-mip detail because truncation is purely distance-driven.
    pub negative_mip_cap_quality: u32,
}

impl Default for RenderParams {
    fn default() -> Self {
        RenderParams {
            mip_quality: oracle_mip_quality(2, false),
            object_fog_distance_cells: 512,
            fov_num: 1,
            fov_den: 4, // quarter circle
            camera_pitch: 0,
            viewport_x: 0,
            viewport_y: 0,
            viewport_width: 0,
            viewport_height: 0,
            optical_viewport_height: 0,
            projection_width: 0,
            projection_height: 0,
            enhanced_projection_precision: false,
            cloud_scroll_x: 0,
            cloud_scroll_z: 0,
            negative_mip_cap_quality: 0,
        }
    }
}

/// Coarse timing breakdown for the software terrain compositor. This is
/// diagnostic data for the headless harness; the render result is unaffected.
#[derive(Clone, Copy, Debug, Default)]
pub struct VoxelRenderTiming {
    /// Frame/depth clear plus sky-gradient fill.
    pub setup_sky: std::time::Duration,
    /// Column-marched heightfield pass.
    pub terrain_march: std::time::Duration,
    /// Analytic cloud-plane pass, summed across the compositor order.
    pub cloud_plane: std::time::Duration,
}

/// A frame target: indexed-color pixels plus depth, row-major.
pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    /// Per-pixel depth in normalized shared units (u32::MAX = sky/infinite).
    /// Values below the old u16 span keep the same numeric scale as the
    /// oracle-compatible representation; the wider lane removes far-depth wrap.
    pub depth: Vec<u32>,
    /// Optional shared 256×256 palette-pair translucency table indexed as
    /// `source<<8 | destination`, the oracle DAT_00417a00 shape. Polygon
    /// deferred blend classes consume it when the host has palette knowledge;
    /// terrain rendering itself never does.
    pub blend_table: Option<std::sync::Arc<Vec<u8>>>,
    /// Optional shared 64×256 primary shade table indexed as
    /// `row<<8 | framebuffer byte`, the oracle DAT_0041e378 shape. Polygon
    /// and effect helpers consume it for hi-color filter textures whenever
    /// distance fog has not already supplied the same table explicitly.
    pub shade_table: Option<std::sync::Arc<Vec<u8>>>,
}

impl Frame {
    pub fn new(width: usize, height: usize) -> Self {
        Frame {
            width,
            height,
            pixels: vec![0u8; width * height],
            depth: vec![u32::MAX; width * height],
            blend_table: None,
            shade_table: None,
        }
    }

    /// Resize in place, reusing the backing allocation. Shrinking truncates
    /// (capacity is retained); re-growing within the high-water mark never
    /// reallocates, so a frame whose overscan size tracks a smoothly varying
    /// roll angle amortizes to zero allocation per frame. Contents are not
    /// preserved across a shape change - every renderer pass rewrites the
    /// full frame each use.
    pub fn set_size(&mut self, width: usize, height: usize) {
        if self.width == width && self.height == height {
            return;
        }
        self.width = width;
        self.height = height;
        self.pixels.resize(width * height, 0);
        self.depth.resize(width * height, u32::MAX);
    }
}

/// Fixed-point sine/cosine, angle full-circle = 2^32, output 2.30 fixed.
/// Public so camera controllers move along the same vectors the renderer
/// marches. The implementation lives in cg-mission because deterministic
/// fixed-point trig is shared simulation/rendering math, not presentation.
pub fn sin32(angle: u32) -> i64 {
    cg_mission::fixed_trig::sin32(angle)
}

pub fn cos32(angle: u32) -> i64 {
    cg_mission::fixed_trig::cos32(angle)
}

/// Oracle DAT_004291b0 quality-scalar configuration chain (byte decode at
/// 004c03eb..004c03fc, inset override at 004b4f9d..004b4fcf): terrain detail
/// byte `d` gives `(d + 2) * 0x2c00`; a narrow inset - viewport width at most
/// half the framebuffer row pitch - replaces it with `(quality >> 3) * 3`,
/// exactly 3/8 with the oracle's shift-first truncation.
pub fn oracle_mip_quality(terrain_detail: u32, narrow_inset: bool) -> u32 {
    const QUALITY_STEP: u32 = 11 * 1024;
    let quality = (terrain_detail + 2) * QUALITY_STEP;
    if narrow_inset {
        (quality >> 3) * 3
    } else {
        quality
    }
}

/// First mip0 -> mip1 pyramid crossing in planar camera-forward terrain
/// cells, the byte-decoded oracle chain:
/// `floor(DAT_004291b0 * cos31(roll) / 2^39) + 1` in the oracle's
/// amplitude-0x7fffffff trig, with roll clamped to +/-0x22000000 before the
/// cosine. Viewport width, zoom/FOV, aspect scale, viewport height, and the
/// roll secant inside the oracle distance-step quantum all cancel when the
/// threshold is converted back to planar forward-depth cells - they must NOT
/// be multiplied in again; the quality scalar and one roll cosine factor are
/// the only survivors. With this renderer's amplitude-2^30 `cos32` the
/// ceiling form below reproduces the oracle integer crossings (176 cells at
/// detail 2 zero roll) because the oracle's amplitude-0x7fffffff cosine sits
/// one fixed-point unit below 1.0, which is exactly what the strict
/// `distance > threshold` oracle edge contributes.
pub fn mip0_crossing_cells(mip_quality: u32, roll: u32) -> i64 {
    let clamped_roll_angle = (roll as i32).clamp(-570_425_344, 570_425_344) as u32;
    // The oracle's amplitude-0x7fffffff cosine can never reach 1.0, while
    // this renderer's CORDIC 2.30 cosine overshoots 2^30 by a few
    // fixed-point units at exact cardinal angles. Clamping at exactly 1.0
    // reproduces the oracle's integer crossings: at zero roll the oracle
    // ratio is 176·(1 − 2^-31), strictly below 176, and its floor-plus-one
    // edge yields 176 - identically the ceiling of exactly 176. Away from
    // cardinals the clamp is inert and the sub-2^-31 amplitude difference
    // does not move any integer crossing.
    let roll_cosine = cos32(clamped_roll_angle).min(1i64 << 30);
    // Ceiling division by 2^38 written out: the oracle crossing integer is
    // floor(q * cos31 / 2^39) + 1 at amplitude 0x7fffffff, and the ceiling at
    // this renderer's amplitude-2^30 cosine is the same edge (the numerator
    // is nonnegative throughout the clamped roll range).
    let quality_cosine_product = mip_quality as i64 * roll_cosine;
    (quality_cosine_product + (1i64 << 38) - 1) >> 38
}
