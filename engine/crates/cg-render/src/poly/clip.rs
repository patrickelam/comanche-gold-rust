use super::projection::oracle_project_camera_point;
use super::{OracleTriVertex, PolyCamera};

/// Oracle near-plane clip threshold `DAT_0041e778` - byte-verified at
/// 0x44000, not the former 0x1000 approximation: close geometry is clipped
/// 68x farther out than the prototype allowed.
pub(super) const NEAR: i64 = 278_528;

/// Attributed form of the near-clipped triangle fan. `screen` is filled after
/// clipping; the clip itself interpolates camera position, texture UV, and
/// the already-evaluated vertex-light coordinate at intersection vertices.
pub(super) struct ClippedOracleVertices {
    pub(super) points: [OracleTriVertex; 4],
    pub(super) len: usize,
}

impl ClippedOracleVertices {
    fn new(seed: OracleTriVertex) -> Self {
        Self { points: [seed; 4], len: 0 }
    }

    fn push(&mut self, point: OracleTriVertex) {
        debug_assert!(self.len < self.points.len());
        if self.len < self.points.len() {
            self.points[self.len] = point;
            self.len += 1;
        }
    }

    pub(super) fn as_slice(&self) -> &[OracleTriVertex] {
        &self.points[..self.len]
    }
}

#[inline]
fn clip_lerp_i64(start: i64, end: i64, numerator: i64, denominator: i64) -> i64 {
    (start as i128 + ((end as i128 - start as i128) * numerator as i128) / denominator as i128) as i64
}

fn clip_intersection(previous: OracleTriVertex, current: OracleTriVertex) -> OracleTriVertex {
    let denominator = current.cam.2 - previous.cam.2;
    let numerator = NEAR - previous.cam.2;
    OracleTriVertex {
        cam: (
            clip_lerp_i64(previous.cam.0, current.cam.0, numerator, denominator),
            clip_lerp_i64(previous.cam.1, current.cam.1, numerator, denominator),
            NEAR,
        ),
        screen: (0, 0, 0),
        uv: (
            clip_lerp_i64(previous.uv.0, current.uv.0, numerator, denominator),
            clip_lerp_i64(previous.uv.1, current.uv.1, numerator, denominator),
        ),
        shade: clip_lerp_i64(
            previous.shade as i64,
            current.shade as i64,
            numerator,
            denominator,
        ) as u32,
    }
}

/// Clip a camera-space attributed triangle fan input against z=NEAR. The
/// oracle emits one or two replacement triangles for one/two corners behind
/// the plane; Sutherland-Hodgman clipping is the same geometric operation in
/// a form that also tolerates numerical edge cases.
pub(super) fn clip_near_vertices(input: &[OracleTriVertex; 3]) -> ClippedOracleVertices {
    let mut out = ClippedOracleVertices::new(input[0]);
    let mut previous = input[2];
    let mut previous_inside = previous.cam.2 >= NEAR;
    for &current in input {
        let current_inside = current.cam.2 >= NEAR;
        if current_inside != previous_inside && current.cam.2 != previous.cam.2 {
            out.push(clip_intersection(previous, current));
        }
        if current_inside {
            out.push(current);
        }
        previous = current;
        previous_inside = current_inside;
    }
    out
}

pub(super) fn project_clipped_vertices(
    camera: &PolyCamera,
    clipped: &mut ClippedOracleVertices,
) {
    for vertex in &mut clipped.points[..clipped.len] {
        // Oracle vertex projection (00425aa0): direct projection, never a
        // framebuffer rotation. The shared helper carries the exact ordering:
        // first xraw shears y through DAT_0042993a, then the resulting ybase
        // shears x through DAT_00429946, with wrapping ×8 operands.
        vertex.screen = oracle_project_camera_point(camera, vertex.cam);
    }
}
