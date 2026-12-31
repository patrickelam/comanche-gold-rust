use cg_shell::wgpu;
use cg_shell::GpuWorldViewport;

use super::{GpuScene, WORLD_UNITS_PER_CELL};

fn push_vec4(bytes: &mut Vec<u8>, values: [f32; 4]) {
    for value in values {
        bytes.extend_from_slice(&value.to_ne_bytes());
    }
}

pub(crate) fn write_u32_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    data: &[u32],
) {
    let unpadded_row_bytes = width as usize * 4;
    let padded_row_bytes = (unpadded_row_bytes + 255) & !255;
    let mut bytes = vec![0u8; padded_row_bytes * height as usize];
    for (texel_index, value) in data.iter().enumerate() {
        let texel_x = texel_index % width as usize;
        let texel_y = texel_index / width as usize;
        let byte_offset = texel_y * padded_row_bytes + texel_x * 4;
        bytes[byte_offset..byte_offset + 4].copy_from_slice(&value.to_ne_bytes());
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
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
}

pub(crate) fn write_u8_texture(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    mip_level: u32,
    width: u32,
    height: u32,
    data: &[u8],
) {
    let unpadded_row_bytes = width as usize;
    let padded_row_bytes = (unpadded_row_bytes + 255) & !255;
    let mut bytes = vec![0u8; padded_row_bytes * height as usize];
    for row in 0..height as usize {
        let source_row_start = row * width as usize;
        let padded_row_start = row * padded_row_bytes;
        bytes[padded_row_start..padded_row_start + width as usize].copy_from_slice(
            &data[source_row_start..source_row_start + width as usize],
        );
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level,
            origin: wgpu::Origin3d::ZERO,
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
}

pub(crate) fn uniform_bytes(
    scene: &GpuScene,
    viewport: GpuWorldViewport,
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    fog_rgb: [f32; 3],
    sky_rgb: [f32; 3],
    srgb_target: bool,
    coarse_shift: u32,
    terrain_detail: bool,
    terrain_max_height: f32,
    clouds: Option<&cg_render::CloudLayer>,
    intermediate_shift: Option<u32>,
    aperture_center_offset_ndc: f32,
) -> Vec<u8> {
    let aspect = viewport.source_width.max(1) as f32 / viewport.source_height.max(1) as f32;
    let focal_x = scene.zoom_focal_scale.max(0.1);
    let focal_y = focal_x * aspect;
    let far = scene.max_distance_cells.max(32.0);
    let mut bytes = Vec::with_capacity(176);
    push_vec4(&mut bytes, [
        scene.camera_x as f32 / WORLD_UNITS_PER_CELL,
        scene.camera_z as f32 / WORLD_UNITS_PER_CELL,
        scene.camera_alt as f32 / WORLD_UNITS_PER_CELL,
        scene.max_distance_cells,
    ]);
    push_vec4(&mut bytes, [right[0], right[1], right[2], focal_x]);
    push_vec4(&mut bytes, [up[0], up[1], up[2], focal_y]);
    push_vec4(&mut bytes, [forward[0], forward[1], forward[2], far]);
    push_vec4(&mut bytes, [fog_rgb[0], fog_rgb[1], fog_rgb[2], 0.0]);
    push_vec4(&mut bytes, [sky_rgb[0], sky_rgb[1], sky_rgb[2], 0.0]);
    push_vec4(&mut bytes, [
        if srgb_target { 1.0 } else { 0.0 },
        (1u32 << coarse_shift) as f32,
        if terrain_detail { 1.0 } else { 0.0 },
        viewport.surface_width.max(1) as f32,
    ]);
    push_vec4(&mut bytes, [scene.sun_light[0], scene.sun_light[1], scene.sun_light[2], terrain_max_height]);
    push_vec4(&mut bytes, [
        clouds
            .map(|clouds| clouds.altitude as f32 / WORLD_UNITS_PER_CELL)
            .unwrap_or(0.0),
        if clouds.is_some_and(|clouds| clouds.altitude != 0 && !clouds.mips.is_empty()) {
            1.0
        } else {
            0.0
        },
        clouds.map(|clouds| clouds.size as f32).unwrap_or(1.0),
        clouds
            .map(|clouds| clouds.mips.len().saturating_sub(1) as f32)
            .unwrap_or(0.0),
    ]);
    push_vec4(&mut bytes, [
        scene.terrain_detail_mip0_cells.max(1.0),
        scene.terrain_detail_cutoff_cells.max(1.0),
        intermediate_shift.unwrap_or(0) as f32,
        if intermediate_shift.is_some() { 1.0 } else { 0.0 },
    ]);
    push_vec4(&mut bytes, [
        aperture_center_offset_ndc,
        scene.sun_glare_level as f32,
        0.0,
        0.0,
    ]);
    bytes
}
