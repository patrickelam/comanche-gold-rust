use std::collections::HashMap;
use std::rc::Rc;

use cg_asset::three_do::Model;
use cg_mission::{RotationTrig, TransformEntry};
use cg_shell::wgpu;

use super::projection::{
    clip_object_triangle_near, face_color_index, gpu_cross_area_pixels, gpu_projected_point,
    normalize, subdivide_gpu_object_triangle, ObjectCorner,
};
use super::{GpuScene, WORLD_UNITS_PER_CELL};

fn animated_face_index(model: &Model, base_face: usize, anim_regs: &[u8; 8]) -> usize {
    let face = &model.faces[base_face];
    let register = face.anim_register as usize;
    if register == 0 || face.anim_frames == 0 {
        return base_face;
    }
    let frame = anim_regs.get(register).copied().unwrap_or(0) as usize;
    (base_face + frame).min(model.faces.len() - 1)
}

/// Shelf-packed indexed-texture atlas shared by every 3DO texture in the
/// mission. Keys are model identity plus decoded face index because animated
/// flipbook faces are distinct consecutive face records.
pub(crate) struct ObjectTextureAtlas {
    pub(crate) texture: wgpu::Texture,
    width: u32,
    height: u32,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    // Each entry keeps an Rc clone of its model alive for as long as the
    // atlas slot is cached. Without that pin the allocation can be freed at
    // mission unload and a different mission's model can land on the same
    // address, making the raw-pointer key silently alias onto stale texture
    // data - the intermittent wrong/matte vehicle textures.
    entries: HashMap<(usize, usize), (Rc<Model>, [f32; 4])>,
}

impl ObjectTextureAtlas {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let dimension = device.limits().max_texture_dimension_2d.min(4096).max(256);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_object_texture_atlas"),
            size: wgpu::Extent3d {
                width: dimension,
                height: dimension,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        Self {
            texture,
            width: dimension,
            height: dimension,
            cursor_x: 0,
            cursor_y: 0,
            row_height: 0,
            entries: HashMap::new(),
        }
    }

    fn ensure_face(
        &mut self,
        queue: &wgpu::Queue,
        model: &Rc<Model>,
        face_index: usize,
    ) -> Option<[f32; 4]> {
        let face = model.faces.get(face_index)?;
        let pixels = face.texture_pixels.as_ref()?;
        let width = face.texture_width as u32;
        let height = face.texture_height as u32;
        if width == 0 || height == 0 || pixels.len() < (width * height) as usize {
            return None;
        }
        let key = (Rc::as_ptr(model) as usize, face_index);
        if let Some((_, rect)) = self.entries.get(&key) {
            return Some(*rect);
        }
        // One texel of padding prevents neighboring atlas entries from leaking
        // into edge samples while keeping the shader's wrap arithmetic local to
        // the unpadded rect.
        let alloc_width = width.checked_add(2)?;
        let alloc_height = height.checked_add(2)?;
        if alloc_width > self.width || alloc_height > self.height {
            return None;
        }
        if self.cursor_x + alloc_width > self.width {
            self.cursor_x = 0;
            self.cursor_y += self.row_height;
            self.row_height = 0;
        }
        if self.cursor_y + alloc_height > self.height {
            // A full atlas across a long multi-mission session is not a
            // reason to drop faces to flat matte colors. Evict every pinned
            // entry and repack; live models re-upload on their next frame.
            self.entries.clear();
            self.cursor_x = 0;
            self.cursor_y = 0;
            self.row_height = 0;
        }
        let atlas_x = self.cursor_x + 1;
        let atlas_y = self.cursor_y + 1;
        self.cursor_x += alloc_width;
        self.row_height = self.row_height.max(alloc_height);

        // wgpu buffer-to-texture rows are 256-byte aligned. Expand narrow PCX
        // rows into a temporary padded staging image before upload.
        let row_bytes = width as usize;
        let padded_row_bytes = (row_bytes + 255) & !255;
        let mut bytes = vec![0u8; padded_row_bytes * height as usize];
        for row in 0..height as usize {
            let source = row * row_bytes;
            let target = row * padded_row_bytes;
            bytes[target..target + row_bytes]
                .copy_from_slice(&pixels[source..source + row_bytes]);
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: atlas_x,
                    y: atlas_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row_bytes as u32),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let rect = [
            atlas_x as f32,
            atlas_y as f32,
            width as f32,
            height as f32,
        ];
        self.entries.insert(key, (Rc::clone(model), rect));
        Some(rect)
    }
}

fn object_light_row(normal: [f32; 3], sun_light: [f32; 3], double_sided: bool) -> f32 {
    let light_dot = normal[0] * sun_light[0] + normal[1] * sun_light[1] + normal[2] * sun_light[2];
    let magnitude = if double_sided {
        light_dot.abs()
    } else if light_dot >= 0.0 {
        light_dot
    } else {
        -light_dot * 0.125
    };
    // Oracle object lighting uses ambient base 0x30 and diffuse scale 0xc8.
    // A unit normalized dot corresponds to magnitude 0x80 in the oracle's
    // fixed-point light/normal units, so the diffuse contribution peaks at
    // 100 rather than the raw scale byte 200. Row 0x20 is identity; higher
    // rows intentionally move toward the mission haze color.
    let primary = (48.0 + 100.0 * magnitude.clamp(0.0, 1.0)).min(255.0);
    (primary * 0.25).min(63.0)
}

fn face_light_row(
    face: &cg_asset::three_do::Face,
    normal: [f32; 3],
    sun_light: [f32; 3],
    double_sided: bool,
) -> f32 {
    if face.transparency_key != 0 {
        // Face byte +0x0f is a fixed illumination base in the oracle, not a
        // texture transparency color. It bypasses diffuse evaluation.
        // The oracle's returned coordinate is (key << 1) << 5; its high byte
        // is the shade-table row. Algebraically that row is key / 4, so 0x80
        // is the identity row rather than maximum haze.
        ((face.transparency_key as f32) * 0.25).min(61.5)
    } else {
        object_light_row(normal, sun_light, double_sided)
    }
}

#[derive(Default)]
pub(crate) struct GpuObjectScratch {
    transformed: Vec<[f32; 3]>,
    transformed_normals: Vec<[f32; 3]>,
    rotation_trig: Vec<RotationTrig>,
    leaves: Vec<[ObjectCorner; 3]>,
}

fn ordered_transform_entries(
    entries: &[TransformEntry],
) -> impl Iterator<Item = TransformEntry> + '_ {
    entries
        .iter()
        .skip(1)
        .rev()
        .copied()
        .chain(entries.first().copied())
}

fn rotate_ordered_transform_stack(
    x: i32,
    z: i32,
    y: i32,
    ordered_trig: &[RotationTrig],
) -> (i32, i32, i32) {
    let mut vector = [x, z, y];
    for trig in ordered_trig {
        vector = cg_mission::forward_rotate_vector(vector, *trig);
    }
    (vector[0], vector[1], vector[2])
}

fn transform_part_normal(normal: [i32; 3], ordered_trig: &[RotationTrig]) -> [f32; 3] {
    let (x, z, y) = rotate_ordered_transform_stack(normal[0], normal[1], normal[2], ordered_trig);
    normalize([x as f32, z as f32, y as f32])
}

fn append_encoded_vertex(
    bytes: &mut Vec<u8>,
    position: [f32; 3],
    color: [f32; 4],
    uv: [f32; 2],
    atlas: [f32; 4],
    params: [f32; 2],
) {
    bytes.reserve(60);
    for value in position
        .iter()
        .chain(color.iter())
        .chain(uv.iter())
        .chain(atlas.iter())
        .chain(params.iter())
    {
        bytes.extend_from_slice(&value.to_ne_bytes());
    }
}

pub(crate) fn push_object_vertices(
    scene: &GpuScene,
    palette: &[[u8; 3]; 256],
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    viewport_width: f32,
    viewport_height: f32,
    atlas: &mut ObjectTextureAtlas,
    queue: &wgpu::Queue,
    scratch: &mut GpuObjectScratch,
    opaque: &mut Vec<u8>,
    translucent: &mut Vec<u8>,
    post_opaque: &mut Vec<u8>,
    post_translucent: &mut Vec<u8>,
) {
    opaque.clear();
    translucent.clear();
    post_opaque.clear();
    post_translucent.clear();
    let focal_x = scene.zoom_focal_scale.max(0.1);
    let focal_y = focal_x * (viewport_width.max(1.0) / viewport_height.max(1.0));
    for part in &scene.objects {
        let model_rc = &part.model;
        let model = part.model.as_ref();
        let origin_dx = cg_render::object_delta32(part.x - scene.camera_x);
        let origin_dz = cg_render::object_delta32(part.z - scene.camera_z);
        let origin_dy = part.y - scene.camera_alt;
        scratch.rotation_trig.clear();
        scratch
            .rotation_trig
            .extend(ordered_transform_entries(&part.entries).map(RotationTrig::for_entry));
        scratch.transformed.clear();
        if let Some(camera_vertices) = part.camera_vertices.as_ref() {
            scratch.transformed.extend_from_slice(camera_vertices);
        } else if let Some(world_vertices) = part.world_vertices.as_ref() {
            for &(world_x, world_y, world_z) in world_vertices {
                let world = [
                    cg_render::object_delta32(world_x - scene.camera_x) as f32
                        / WORLD_UNITS_PER_CELL,
                    cg_render::object_delta32(world_z - scene.camera_z) as f32
                        / WORLD_UNITS_PER_CELL,
                    (world_y - scene.camera_alt) as f32 / WORLD_UNITS_PER_CELL,
                ];
                let camera_x = world[0] * right[0] + world[1] * right[1] + world[2] * right[2];
                let camera_y = world[0] * up[0] + world[1] * up[1] + world[2] * up[2];
                let camera_z = world[0] * forward[0] + world[1] * forward[1] + world[2] * forward[2];
                scratch.transformed.push([camera_x, camera_y, camera_z]);
            }
        } else {
            for vertex in &model.vertices {
                let scaled_x = ((vertex.x as i64 * part.scale) >> 16) as i32;
                let scaled_z = ((vertex.y as i64 * part.scale) >> 16) as i32;
                let scaled_y = ((vertex.z as i64 * part.scale) >> 16) as i32;
                let (local_x, local_z, local_y) = rotate_ordered_transform_stack(
                    scaled_x,
                    scaled_z,
                    scaled_y,
                    &scratch.rotation_trig,
                );
                let offset_x = (origin_dx + i64::from(local_x)) as f32 / WORLD_UNITS_PER_CELL;
                let offset_z = (origin_dz + i64::from(local_z)) as f32 / WORLD_UNITS_PER_CELL;
                let offset_y = (origin_dy + i64::from(local_y)) as f32 / WORLD_UNITS_PER_CELL;
                let world = [offset_x, offset_z, offset_y];
                let camera_x = world[0] * right[0] + world[1] * right[1] + world[2] * right[2];
                let camera_y = world[0] * up[0] + world[1] * up[1] + world[2] * up[2];
                let camera_z = world[0] * forward[0] + world[1] * forward[1] + world[2] * forward[2];
                scratch.transformed.push([camera_x, camera_y, camera_z]);
            }
        }
        scratch.transformed_normals.clear();
        if scene.object_lighting.is_none() && part.world_vertices.is_none() && part.camera_vertices.is_none() {
            for &normal in &model.normals {
                let transformed_normal = transform_part_normal(normal, &scratch.rotation_trig);
                scratch.transformed_normals.push(transformed_normal);
            }
        }
        let instance_lighting = scene.object_lighting.as_ref().map(|lighting| {
            cg_render::poly::instance_lighting(
                lighting,
                part.x,
                part.y,
                part.z,
                scene.camera_x,
                scene.camera_alt,
                scene.camera_z,
                &part.entries,
            )
        });
        for triangle in &model.triangles {
            let base_face = triangle.face.saturating_add(part.face_offset);
            if base_face >= model.faces.len() {
                continue;
            }
            let face_index = if part.face_offset == 0 {
                animated_face_index(model, base_face, &part.anim_regs)
            } else {
                base_face
            };
            let Some(face) = model.faces.get(face_index) else {
                continue;
            };
            // Class 0x100 with mode byte 0x80 is the oracle's invisible
            // placeholder combination.
            if face.flags & (1 << 8) != 0 && face.transparency_key == 128 {
                continue;
            }
            let texture_rect = atlas.ensure_face(queue, model_rc, face_index);
            let hi_filter = face.flags & (1 << 7) != 0 && texture_rect.is_some();
            let color_index = face_color_index(face, palette);
            let alpha = if let Some(alpha_override) = part.alpha_override {
                alpha_override
            } else if hi_filter {
                0.35
            } else {
                match face.flags & ((1 << 9) | (1 << 10)) {
                    512 => 0.75,
                    1024 => 0.50,
                    1536 => 0.25,
                    _ if face.flags & (1 << 8) != 0 => 0.45,
                    _ => 1.0,
                }
            };
            let textured = if texture_rect.is_some() { 1.0 } else { 0.0 };
            let filter = if hi_filter { 1.0 } else { 0.0 };
            let class100 = if !hi_filter && face.flags & (1 << 8) != 0 && face.flags & ((1 << 9) | (1 << 10)) == 0 {
                1.0
            } else {
                0.0
            };
            // Flag 0x40 is only the double-sided/deferred-ordering bit; it is
            // not alpha coverage. Hardware depth must still be written for
            // those opaque vehicle/building panels. True transparent/filter
            // families are hi-color 0x80 plus the 0x100/0x200/0x400 classes.
            let transparent_family =
                hi_filter || face.flags & ((1 << 8) | (1 << 9) | (1 << 10)) != 0;
            let vertex_target = match (part.post_cloud, transparent_family) {
                (false, false) => &mut *opaque,
                (false, true) => &mut *translucent,
                (true, false) => &mut *post_opaque,
                (true, true) => &mut *post_translucent,
            };
            let double_sided = face.flags & (1 << 6) != 0;
            let mut source_positions = [[0.0; 3]; 3];
            let mut all_positions_valid = true;
            for (corner, vertex_index) in triangle.verts.iter().enumerate() {
                if let Some(position) = scratch.transformed.get(*vertex_index).copied() {
                    source_positions[corner] = position;
                } else {
                    all_positions_valid = false;
                }
            }
            if !all_positions_valid {
                continue;
            }
            let source_projected = source_positions.map(|position| {
                gpu_projected_point(position, focal_x, focal_y, viewport_width, viewport_height)
            });
            let source_signed_area = (source_projected[1][0] - source_projected[0][0])
                * (source_projected[2][1] - source_projected[0][1])
                - (source_projected[2][0] - source_projected[0][0])
                    * (source_projected[1][1] - source_projected[0][1]);

            // GPU front faces are positive because the clip y axis is opposite
            // the oracle raster plane. Oracle front winding uses all-ones
            // polarity in the fixed-point light evaluator.
            let winding_polarity = if source_signed_area > 0.0 { !0u32 } else { 0 };
            let exact_rows = instance_lighting.as_ref().map(|lighting| {
                let normals = triangle.normals.map(|normal| {
                    model.normals.get(normal).copied().unwrap_or([0, 0, 0])
                });
                cg_render::poly::evaluate_face_corner_lighting_with_instance(
                    lighting,
                    face,
                    normals,
                    winding_polarity,
                )
                .map(|coordinate| ((coordinate >> 8).min(63)) as f32)
            });
            let empty_corner = ObjectCorner {
                position: [0.0; 3],
                uv: [0.0; 2],
                shade_row: 0.0,
            };
            let mut corners = [empty_corner; 3];
            let mut corner_count = 0usize;
            for (corner, vertex_index) in triangle.verts.iter().enumerate() {
                if let (Some(position), Some(vertex)) = (
                    scratch.transformed.get(*vertex_index).copied(),
                    model.vertices.get(*vertex_index),
                ) {
                    let shade_row = if part.world_vertices.is_some() || part.camera_vertices.is_some() {
                        -1.0
                    } else {
                        exact_rows.map(|rows| rows[corner]).unwrap_or_else(|| {
                            triangle
                                .normals
                                .get(corner)
                                .and_then(|&normal| scratch.transformed_normals.get(normal))
                                .map(|normal| face_light_row(face, *normal, scene.sun_light, double_sided))
                                .unwrap_or(24.0)
                        })
                    };
                    corners[corner_count] = ObjectCorner {
                        position,
                        uv: [
                            vertex.u as f32 / 65536.0,
                            vertex.v as f32 / 65536.0,
                        ],
                        shade_row,
                    };
                    corner_count += 1;
                }
            }
            if corner_count != 3 {
                continue;
            }
            let clipped = clip_object_triangle_near(corners);
            let clipped = clipped.as_slice();
            for fan_index in 1..clipped.len().saturating_sub(1) {
                let triangle = [clipped[0], clipped[fan_index], clipped[fan_index + 1]];
                let projected = triangle.map(|corner| {
                    gpu_projected_point(
                        corner.position,
                        focal_x,
                        focal_y,
                        viewport_width,
                        viewport_height,
                    )
                });
                let signed_area = (projected[1][0] - projected[0][0])
                    * (projected[2][1] - projected[0][1])
                    - (projected[2][0] - projected[0][0]) * (projected[1][1] - projected[0][1]);
                // GPU y-positive clip orientation is opposite the oracle's
                // y-down raster plane, so oracle-front triangles have positive
                // signed area here. Negative/zero area is a backface unless the
                // face is explicitly double-sided.
                if !double_sided && signed_area <= 0.0 {
                    continue;
                }
                scratch.leaves.clear();
                subdivide_gpu_object_triangle(
                    triangle,
                    focal_x,
                    focal_y,
                    viewport_width,
                    viewport_height,
                    texture_rect.is_some(),
                    0,
                    &mut scratch.leaves,
                );
                for leaf_triangle in scratch.leaves.iter().copied() {
                    let leaf_projected = leaf_triangle.map(|corner| {
                        gpu_projected_point(
                            corner.position,
                            focal_x,
                            focal_y,
                            viewport_width,
                            viewport_height,
                        )
                    });
                    let leaf_cross = gpu_cross_area_pixels(leaf_projected);
                    // Oracle recursive areas are cross_pixels×128. Quality
                    // index 1 flattens mid-size detail for areas in
                    // (0x7f,0x0c00), corresponding to roughly 1..24 pixels
                    // of projected cross magnitude. Such triangles lose
                    // gouraud interpolation; ordinary textured faces also
                    // collapse through the palette-pair mip probe.
                    let mip_flat = leaf_cross > 0.992 && leaf_cross < 24.0;
                    let flat_row = if mip_flat {
                        Some(
                            (leaf_triangle[0].shade_row * 2.0
                                + leaf_triangle[1].shade_row
                                + leaf_triangle[2].shade_row)
                                * 0.25,
                        )
                    } else {
                        None
                    };
                    let mut leaf_textured = textured;
                    let mut leaf_color = color_index;
                    let mut leaf_visible = true;
                    if mip_flat && !hi_filter && face.flags & 8 != 0 {
                        if let (Some(pixels), Some(_rect)) = (face.texture_pixels.as_ref(), texture_rect) {
                            let width = face.texture_width;
                            let height = face.texture_height;
                            if width != 0 && height != 0 && pixels.len() >= width * height {
                                let uv16 = leaf_triangle.map(|corner| {
                                    [
                                        (corner.uv[0] * 65536.0).round() as i32,
                                        (corner.uv[1] * 65536.0).round() as i32,
                                    ]
                                });
                                let weighted_u = uv16[0][0]
                                    .wrapping_mul(2)
                                    .wrapping_add(uv16[1][0])
                                    .wrapping_add(uv16[2][0]);
                                let weighted_v = uv16[0][1]
                                    .wrapping_mul(2)
                                    .wrapping_add(uv16[1][1])
                                    .wrapping_add(uv16[2][1]);
                                let center_index = cg_render::poly::oracle_texture_index(
                                    i64::from(weighted_u),
                                    i64::from(weighted_v),
                                    width.trailing_zeros(),
                                    height.trailing_zeros(),
                                    true,
                                );
                                let probe_index = cg_render::poly::oracle_texture_index(
                                    i64::from(uv16[1][0]),
                                    i64::from(uv16[1][1]),
                                    width.trailing_zeros(),
                                    height.trailing_zeros(),
                                    false,
                                );
                                let center_texel = pixels.get(center_index).copied().unwrap_or(0);
                                let probe_texel = pixels.get(probe_index).copied().unwrap_or(0);
                                leaf_color = scene
                                    .blend_table
                                    .as_ref()
                                    .filter(|table| table.len() >= 65_536)
                                    .map(|table| {
                                        table[((center_texel as usize) << 8) | probe_texel as usize]
                                    })
                                    .unwrap_or(center_texel);
                                if leaf_color == 0 {
                                    leaf_visible = false;
                                }
                                leaf_textured = 0.0;
                            }
                        }
                    }
                    if !leaf_visible {
                        continue;
                    }
                    for corner in leaf_triangle {
                        append_encoded_vertex(
                            vertex_target,
                            corner.position,
                            [
                                flat_row.unwrap_or(corner.shade_row),
                                leaf_color as f32,
                                class100,
                                alpha,
                            ],
                            corner.uv,
                            if leaf_textured != 0.0 {
                                texture_rect.unwrap_or([0.0; 4])
                            } else {
                                [0.0; 4]
                            },
                            [leaf_textured, filter],
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_transform_trig_matches_per_vector_stack_rotation() {
        let entries = [
            TransformEntry {
                pitch: 0x1111_1111,
                roll: 0x2222_2222,
                yaw: 0x3333_3333,
            },
            TransformEntry {
                pitch: 0x4000_0001,
                roll: 0x8000_0001,
                yaw: 0xc000_0001,
            },
            TransformEntry {
                pitch: 0,
                roll: 1,
                yaw: 0xffff_ffff,
            },
        ];
        let ordered_trig: Vec<_> = ordered_transform_entries(&entries)
            .map(RotationTrig::for_entry)
            .collect();
        let vectors = [
            (0, 0, 0),
            (1 << 16, 0, 0),
            (0, -(1 << 16), 0x1234_5678),
            (-0x1234_5678, 0x2345_6789, -0x3456_789a),
        ];
        for (x, z, y) in vectors {
            assert_eq!(
                rotate_ordered_transform_stack(x, z, y, &ordered_trig),
                cg_mission::rotate_transform_stack(x, z, y, &entries, entries.len())
            );
        }
        assert_eq!(
            rotate_ordered_transform_stack(1, 2, 3, &[]),
            cg_mission::rotate_transform_stack(1, 2, 3, &[], 0)
        );
    }

    #[test]
    fn encoded_vertex_uses_the_legacy_float_field_order() {
        let mut bytes = Vec::new();
        append_encoded_vertex(
            &mut bytes,
            [1.0, 2.0, 3.0],
            [4.0, 5.0, 6.0, 7.0],
            [8.0, 9.0],
            [10.0, 11.0, 12.0, 13.0],
            [14.0, 15.0],
        );
        let values: [f32; 15] = [
            1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0,
            15.0,
        ];
        let expected: Vec<u8> = values
            .iter()
            .flat_map(|value| (*value).to_ne_bytes())
            .collect();
        assert_eq!(bytes, expected);
    }
}
