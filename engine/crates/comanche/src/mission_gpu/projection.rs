use cg_mission::TransformEntry;

use super::WORLD_UNITS_PER_CELL;

fn angle_radians(angle: u32) -> f32 {
    angle as f32 * (std::f32::consts::TAU / 4294967296.0)
}

fn cross(first: [f32; 3], second: [f32; 3]) -> [f32; 3] {
    [
        first[1] * second[2] - first[2] * second[1],
        first[2] * second[0] - first[0] * second[2],
        first[0] * second[1] - first[1] * second[0],
    ]
}

pub(crate) fn normalize(vector: [f32; 3]) -> [f32; 3] {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2])
        .sqrt()
        .max(0.00001);
    [vector[0] / length, vector[1] / length, vector[2] / length]
}

pub(crate) fn sun_light_vector(sun_pitch_angle: u32, sun_bearing: u32) -> [f32; 3] {
    let (light_x, light_z, light_y) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -(1 << 24),
        0,
        TransformEntry {
            pitch: sun_pitch_angle,
            roll: 0,
            yaw: sun_bearing,
        },
    );
    normalize([light_x as f32, light_z as f32, light_y as f32])
}

pub(crate) fn camera_basis(yaw: u32, pitch: u32, roll: u32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let yaw = angle_radians(yaw);
    let pitch = angle_radians(pitch);
    let roll = angle_radians(roll);
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let forward_horizontal = normalize([-sin_yaw, -cos_yaw, 0.0]);
    let right_horizontal = normalize([cos_yaw, -sin_yaw, 0.0]);
    let up_horizontal = cross(forward_horizontal, right_horizontal);
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    let forward = normalize([
        forward_horizontal[0] * cos_pitch + up_horizontal[0] * sin_pitch,
        forward_horizontal[1] * cos_pitch + up_horizontal[1] * sin_pitch,
        forward_horizontal[2] * cos_pitch + up_horizontal[2] * sin_pitch,
    ]);
    let up_pitch = normalize([
        up_horizontal[0] * cos_pitch - forward_horizontal[0] * sin_pitch,
        up_horizontal[1] * cos_pitch - forward_horizontal[1] * sin_pitch,
        up_horizontal[2] * cos_pitch - forward_horizontal[2] * sin_pitch,
    ]);
    let (sin_roll, cos_roll) = roll.sin_cos();
    let right = normalize([
        right_horizontal[0] * cos_roll + up_pitch[0] * sin_roll,
        right_horizontal[1] * cos_roll + up_pitch[1] * sin_roll,
        right_horizontal[2] * cos_roll + up_pitch[2] * sin_roll,
    ]);
    let up = normalize([
        up_pitch[0] * cos_roll - right_horizontal[0] * sin_roll,
        up_pitch[1] * cos_roll - right_horizontal[1] * sin_roll,
        up_pitch[2] * cos_roll - right_horizontal[2] * sin_roll,
    ]);
    (right, up, forward)
}

pub(crate) fn nearest_palette_index(rgb: [u8; 3], palette: &[[u8; 3]; 256]) -> u8 {
    let mut best = 0usize;
    let mut best_distance = u32::MAX;
    for (palette_index, candidate) in palette.iter().enumerate() {
        let delta_r = i32::from(candidate[0]) - i32::from(rgb[0]);
        let delta_g = i32::from(candidate[1]) - i32::from(rgb[1]);
        let delta_b = i32::from(candidate[2]) - i32::from(rgb[2]);
        let distance = (delta_r * delta_r + delta_g * delta_g + delta_b * delta_b) as u32;
        if distance < best_distance {
            best = palette_index;
            best_distance = distance;
        }
    }
    best as u8
}

pub(crate) fn face_color_index(
    face: &cg_asset::three_do::Face,
    palette: &[[u8; 3]; 256],
) -> u8 {
    if let Some(texture) = face.texture_pixels.as_ref() {
        if face.texture_width != 0 && face.texture_height != 0 && !texture.is_empty() {
            let center_index =
                (face.texture_height / 2) * face.texture_width + face.texture_width / 2;
            let texel_index = texture.get(center_index).copied().unwrap_or(0);
            if texel_index != face.transparency_key {
                return texel_index;
            }
            if let Some(texel_index) = texture
                .iter()
                .copied()
                .find(|index| *index != face.transparency_key)
            {
                return texel_index;
            }
        }
    }
    if face.flat_color != 0 {
        face.flat_color
    } else {
        nearest_palette_index(face.rgb, palette)
    }
}

const OBJECT_NEAR_PLANE_CELLS: f32 = 0.25;

#[derive(Clone, Copy)]
pub(crate) struct ObjectCorner {
    pub(crate) position: [f32; 3],
    pub(crate) uv: [f32; 2],
    pub(crate) shade_row: f32,
}

const EMPTY_OBJECT_CORNER: ObjectCorner = ObjectCorner {
    position: [0.0; 3],
    uv: [0.0; 2],
    shade_row: 0.0,
};

pub(crate) struct ClippedObjectTriangle {
    corners: [ObjectCorner; 4],
    len: usize,
}

impl ClippedObjectTriangle {
    fn new() -> Self {
        Self {
            corners: [EMPTY_OBJECT_CORNER; 4],
            len: 0,
        }
    }

    fn push(&mut self, corner: ObjectCorner) {
        self.corners[self.len] = corner;
        self.len += 1;
    }

    pub(crate) fn as_slice(&self) -> &[ObjectCorner] {
        &self.corners[..self.len]
    }
}

pub(crate) fn clip_object_triangle_near(corners: [ObjectCorner; 3]) -> ClippedObjectTriangle {
    let mut clipped = ClippedObjectTriangle::new();
    for corner_index in 0..3 {
        let current = corners[corner_index];
        let previous = corners[(corner_index + 2) % 3];
        let current_inside = current.position[2] >= OBJECT_NEAR_PLANE_CELLS;
        let previous_inside = previous.position[2] >= OBJECT_NEAR_PLANE_CELLS;
        if current_inside != previous_inside {
            let denominator = current.position[2] - previous.position[2];
            if denominator.abs() > 0.000001 {
                let blend_t = ((OBJECT_NEAR_PLANE_CELLS - previous.position[2]) / denominator)
                    .clamp(0.0, 1.0);
                let lerp = |from: f32, to: f32| from + (to - from) * blend_t;
                clipped.push(ObjectCorner {
                    position: [
                        lerp(previous.position[0], current.position[0]),
                        lerp(previous.position[1], current.position[1]),
                        OBJECT_NEAR_PLANE_CELLS,
                    ],
                    uv: [
                        lerp(previous.uv[0], current.uv[0]),
                        lerp(previous.uv[1], current.uv[1]),
                    ],
                    shade_row: lerp(previous.shade_row, current.shade_row),
                });
            }
        }
        if current_inside {
            clipped.push(current);
        }
    }
    clipped
}

pub(crate) fn gpu_projected_point(position: [f32; 3], focal_x: f32, focal_y: f32, width: f32, height: f32) -> [f32; 2] {
    let depth = position[2].max(0.0001);
    [
        (position[0] * focal_x / depth + 1.0) * width * 0.5,
        (position[1] * focal_y / depth + 1.0) * height * 0.5,
    ]
}

/// Framebuffer-coordinate form of the object vertex shader's perspective
/// divide. WebGPU NDC positive-Y is up while indexed/framebuffer rows increase
/// downward; `gpu_projected_point` intentionally retains the oracle y-down
/// orientation for CPU winding/area tests, so overlay projection must use this
/// viewport mapping instead.
pub(crate) fn gpu_viewport_point(position: [f32; 3], focal_x: f32, focal_y: f32, width: f32, height: f32) -> [f32; 2] {
    let depth = position[2].max(0.0001);
    [
        (position[0] * focal_x / depth + 1.0) * width * 0.5,
        (1.0 - position[1] * focal_y / depth) * height * 0.5,
    ]
}

pub(crate) fn aperture_center_offset_ndc(
    viewport_height: i32,
    optical_viewport_height: i32,
) -> f32 {
    let viewport_height = viewport_height.max(1);
    let optical_viewport_height = optical_viewport_height.clamp(0, viewport_height);
    1.0 - optical_viewport_height as f32 / viewport_height as f32
}

/// CPU half of the GPU object camera projection for world-anchored overlay
/// points. The indexed HUD is drawn before the shell scales it, so this
/// projection returns source-framebuffer coordinates inside the same world
/// aperture the hardware pass receives. The shell then applies one shared
/// aspect-fit scale to both the overlay and the GPU world.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GpuObjectProjection {
    pub(crate) camera_x: i64,
    pub(crate) camera_z: i64,
    pub(crate) camera_alt: i64,
    pub(crate) yaw: u32,
    pub(crate) pitch: u32,
    pub(crate) roll: u32,
    pub(crate) zoom_focal_scale: f32,
    pub(crate) viewport_x: i32,
    pub(crate) viewport_y: i32,
    pub(crate) viewport_width: i32,
    pub(crate) viewport_height: i32,
    pub(crate) optical_viewport_height: i32,
}

impl GpuObjectProjection {
    /// Project `(x, altitude, z)` into continuous source-framebuffer
    /// coordinates. The returned depth is in GPU terrain cells and uses the
    /// object pass's near-plane rejection exactly.
    pub(crate) fn project_continuous(&self, x: i64, y: i64, z: i64) -> Option<(f32, f32, f32)> {
        let viewport_width = self.viewport_width.max(1) as f32;
        let viewport_height = self.viewport_height.max(1) as f32;
        let (right, up, forward) = camera_basis(self.yaw, self.pitch, self.roll);
        let world = [
            cg_render::object_delta32(x - self.camera_x) as f32 / WORLD_UNITS_PER_CELL,
            cg_render::object_delta32(z - self.camera_z) as f32 / WORLD_UNITS_PER_CELL,
            (y - self.camera_alt) as f32 / WORLD_UNITS_PER_CELL,
        ];
        let camera_x = world[0] * right[0] + world[1] * right[1] + world[2] * right[2];
        let camera_y = world[0] * up[0] + world[1] * up[1] + world[2] * up[2];
        let depth = world[0] * forward[0] + world[1] * forward[1] + world[2] * forward[2];
        if depth < OBJECT_NEAR_PLANE_CELLS {
            return None;
        }
        let focal_x = self.zoom_focal_scale.max(0.1);
        let focal_y = focal_x * (viewport_width / viewport_height);
        let projected = gpu_viewport_point(
            [camera_x, camera_y, depth],
            focal_x,
            focal_y,
            viewport_width,
            viewport_height,
        );
        let center_offset_ndc = aperture_center_offset_ndc(
            self.viewport_height,
            self.optical_viewport_height,
        );
        Some((
            self.viewport_x as f32 + projected[0],
            self.viewport_y as f32 + projected[1] - center_offset_ndc * viewport_height * 0.5,
            depth,
        ))
    }

    /// Project to the nearest indexed-overlay pixel. HUD primitives are
    /// integer-pixel vector art, while the GPU world is continuous; rounding
    /// minimizes the source-space registration error before the shared output
    /// scale is applied.
    pub(crate) fn project(&self, x: i64, y: i64, z: i64) -> Option<(i32, i32)> {
        let (screen_x, screen_y, _) = self.project_continuous(x, y, z)?;
        Some((screen_x.round() as i32, screen_y.round() as i32))
    }
}

pub(crate) fn gpu_cross_area_pixels(points: [[f32; 2]; 3]) -> f32 {
    ((points[1][0] - points[0][0]) * (points[2][1] - points[0][1])
        - (points[2][0] - points[0][0]) * (points[1][1] - points[0][1]))
    .abs()
}

/// Recursively split large textured triangles along the camera-depth span,
/// mirroring the oracle polymgr emitter. Hardware interpolation remains
/// affine within each leaf; subdivision is what makes close wall/roof
/// textures bend with perspective instead of smearing as one affine triangle.
pub(crate) fn subdivide_gpu_object_triangle(
    corners: [ObjectCorner; 3],
    focal_x: f32,
    focal_y: f32,
    width: f32,
    height: f32,
    textured: bool,
    depth: u32,
    out: &mut Vec<[ObjectCorner; 3]>,
) {
    let points = corners.map(|corner| gpu_projected_point(corner.position, focal_x, focal_y, width, height));
    let cross_area = gpu_cross_area_pixels(points);
    // Oracle recursive areas are approximately cross_pixels×128. Quality
    // index 1 subdivides above 0x60000 and flattens textured detail below
    // 0x0c00. Thus cross 3072 is the large-triangle split threshold.
    if textured && cross_area > 3072.0 && depth <= 4 {
        let depths = corners.map(|corner| corner.position[2]);
        let mut min_index = 0usize;
        let mut max_index = 0usize;
        for index in 1..3 {
            if depths[index] <= depths[min_index] {
                min_index = index;
            }
            if depths[index] >= depths[max_index] {
                max_index = index;
            }
        }
        if min_index != max_index
            && depths[min_index] <= (depths[max_index] - depths[min_index]) * 8.0
        {
            let min_corner = corners[min_index];
            let max_corner = corners[max_index];
            let midpoint = ObjectCorner {
                position: [
                    (min_corner.position[0] + max_corner.position[0]) * 0.5,
                    (min_corner.position[1] + max_corner.position[1]) * 0.5,
                    (min_corner.position[2] + max_corner.position[2]) * 0.5,
                ],
                uv: [
                    (min_corner.uv[0] + max_corner.uv[0]) * 0.5,
                    (min_corner.uv[1] + max_corner.uv[1]) * 0.5,
                ],
                shade_row: (min_corner.shade_row + max_corner.shade_row) * 0.5,
            };
            let mut first = corners;
            first[min_index] = midpoint;
            subdivide_gpu_object_triangle(first, focal_x, focal_y, width, height, textured, depth + 1, out);
            let mut second = corners;
            second[max_index] = midpoint;
            subdivide_gpu_object_triangle(second, focal_x, focal_y, width, height, textured, depth + 1, out);
            return;
        }
    }
    out.push(corners);
}
