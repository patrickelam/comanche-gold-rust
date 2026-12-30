//! GPU world renderer used by the interactive shell.
//!
//! The CPU simulation and canonical software renderer remain authoritative
//! oracle references. This module extracts a read-only presentation scene
//! from the mission host, uploads canonical terrain/3DO data, and rasterizes
//! terrain plus mission objects into shared GPU color/depth targets.

pub(crate) mod object;
pub(crate) mod offscreen;
pub(crate) mod passes;
pub(crate) mod projection;
pub(crate) mod renderer;
pub(crate) mod scene;
pub(crate) mod uniforms;

#[cfg(test)]
mod tests;

use std::rc::Rc;

use cg_asset::three_do::Model;
use cg_mission::TransformEntry;

pub(crate) use offscreen::{render_scene_offscreen, render_scene_offscreen_viewport};
pub(crate) use renderer::{padded_intermediate_mip, GpuWorldRenderer};

const WORLD_UNITS_PER_CELL: f32 = 524288.0;
const OBJECT_SCALE: i64 = cg_mission::position_units_for_feet(1);
// The GPU presentation path deliberately uses a far stock-equivalent terrain
// horizon. Interactive users expect the optical horizon rather than the
// original close voxel fade; object LOD/cull distances remain governed by the
// canonical Render Distance preset.
const STOCK_GPU_DISTANCE_CELLS: f32 = 6144.0;
const INITIAL_VERTEX_CAPACITY: usize = 32_768;

#[derive(Clone)]
pub(crate) struct GpuSceneObjectPart {
    pub(crate) model: Rc<Model>,
    pub(crate) x: i64,
    pub(crate) z: i64,
    pub(crate) y: i64,
    pub(crate) entries: Vec<TransformEntry>,
    pub(crate) anim_regs: [u8; 8],
    /// Object matrix scale in the oracle 16.16 one-foot unit system.
    pub(crate) scale: i64,
    /// Flipbook face-record offset selected by ordnance/effect state.
    pub(crate) face_offset: usize,
    /// Oracle effect primitives such as cylindrical billboards and velocity
    /// ribbons are already placed in world space. These tuples use the
    /// simulation's `(x, altitude, z)` order and bypass ordinary model-space
    /// transformation.
    pub(crate) world_vertices: Option<Vec<(i64, i64, i64)>>,
    /// Screen-space celestial/flare primitives are already inverse-projected
    /// into camera-space cell units. They bypass both model/world transforms
    /// and the camera-basis conversion because their screen placement is the
    /// authoritative oracle projection result.
    pub(crate) camera_vertices: Option<Vec<[f32; 3]>>,
    /// Presentation-generated effect coverage overriding the face-family
    /// alpha approximation. The part still uses a transparent face family so
    /// it never writes depth; this value only selects its source-over weight.
    pub(crate) alpha_override: Option<f32>,
    /// Oracle compositing layer for ordnance, precipitation, and lens-flare
    /// imagery. These primitives are drawn after the translucent cloud plane;
    /// ordinary terrain/object geometry remains in the pre-cloud pass.
    pub(crate) post_cloud: bool,
}

#[derive(Clone)]
pub(crate) struct GpuScene {
    pub(crate) camera_x: i64,
    pub(crate) camera_z: i64,
    pub(crate) camera_alt: i64,
    pub(crate) yaw: u32,
    pub(crate) pitch: u32,
    pub(crate) roll: u32,
    pub(crate) zoom_focal_scale: f32,
    pub(crate) max_distance_cells: f32,
    /// Planar forward distance at which signed ray-mip state zero begins in
    /// the oracle terrain ladder. Negative-mip cache sizes are octave
    /// fractions of this context-dependent crossing.
    pub(crate) terrain_detail_mip0_cells: f32,
    /// Distance at which sub-cell detail fades out. Unlike the software
    /// renderer's enhanced-distance optimization, the GPU path intentionally
    /// scales this with Terrain Distance so high-frequency detail remains
    /// visible farther into the extended terrain range.
    pub(crate) terrain_detail_cutoff_cells: f32,
    pub(crate) fog_color_index: u8,
    pub(crate) sky_color_index: u8,
    /// Normalized world-frame direction toward the sun in the renderer's
    /// `(x, z, y)` coordinate order.
    pub(crate) sun_light: [f32; 3],
    /// Mission primary 64×256 shade table used for oracle-style object light
    /// rows. Presentation-only immutable palette data; absence uses identity.
    pub(crate) shade_table: Option<std::sync::Arc<Vec<u8>>>,
    /// Mission palette-pair table used by the oracle mip/flat reduction when
    /// distant textured triangles collapse to one representative color.
    pub(crate) blend_table: Option<std::sync::Arc<Vec<u8>>>,
    /// Oracle sun/occlusion environment for exact fixed-point object lighting.
    pub(crate) object_lighting: Option<cg_render::poly::ObjectLighting>,
    /// Primary shade-table whiteout row contributed by the visible sun-flare
    /// chain. Zero means no glare postprocess contribution.
    pub(crate) sun_glare_level: u8,
    pub(crate) objects: Vec<GpuSceneObjectPart>,
}
