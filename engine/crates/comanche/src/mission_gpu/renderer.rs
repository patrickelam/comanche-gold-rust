use cg_render::Terrain;
use cg_shell::wgpu;

use super::object::{GpuObjectScratch, ObjectTextureAtlas};
use super::uniforms::{write_u32_texture, write_u8_texture};
use super::GpuScene;

pub(crate) struct GpuWorldRenderer {
    pub(crate) terrain_pipeline: wgpu::RenderPipeline,
    pub(crate) object_opaque_pipeline: wgpu::RenderPipeline,
    pub(crate) object_transparent_pipeline: wgpu::RenderPipeline,
    pub(crate) cloud_pipeline: wgpu::RenderPipeline,
    pub(crate) glare_pipeline: wgpu::RenderPipeline,
    pub(crate) bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) uniform_buffer: wgpu::Buffer,
    pub(crate) tads_uniform_buffer: wgpu::Buffer,
    pub(crate) terrain_texture: Option<wgpu::Texture>,
    pub(crate) terrain_token: u64,
    pub(crate) terrain_coarse_shift: u32,
    pub(crate) terrain_intermediate_shift: Option<u32>,
    pub(crate) test_disable_intermediate_rejection: bool,
    pub(crate) terrain_max_height: f32,
    pub(crate) palette_texture: wgpu::Texture,
    pub(crate) object_atlas: ObjectTextureAtlas,
    pub(crate) object_atlas_view: wgpu::TextureView,
    pub(crate) shade_texture: wgpu::Texture,
    pub(crate) shade_texture_view: wgpu::TextureView,
    pub(crate) detail16_texture: wgpu::Texture,
    pub(crate) detail16_view: wgpu::TextureView,
    pub(crate) detail4_texture: wgpu::Texture,
    pub(crate) detail4_view: wgpu::TextureView,
    pub(crate) detail2_texture: wgpu::Texture,
    pub(crate) detail2_view: wgpu::TextureView,
    pub(crate) detail_zero_texture: wgpu::Texture,
    pub(crate) detail_zero_view: wgpu::TextureView,
    pub(crate) blend_texture: wgpu::Texture,
    pub(crate) blend_texture_view: wgpu::TextureView,
    pub(crate) cloud_texture: Option<wgpu::Texture>,
    pub(crate) cloud_texture_view: wgpu::TextureView,
    pub(crate) cloud_token: usize,
    pub(crate) terrain_detail_enabled: bool,
    pub(crate) srgb_target: bool,
    pub(crate) target_format: wgpu::TextureFormat,
    pub(crate) sample_count: u32,
    pub(crate) fxaa_enabled: bool,
    pub(crate) fxaa_pipeline: Option<wgpu::RenderPipeline>,
    pub(crate) fxaa_bind_group_layout: Option<wgpu::BindGroupLayout>,
    pub(crate) fxaa_sampler: Option<wgpu::Sampler>,
    pub(crate) world_texture: Option<(wgpu::Texture, wgpu::TextureView, wgpu::BindGroup, u32, u32)>,
    pub(crate) bind_group: Option<wgpu::BindGroup>,
    pub(crate) tads_bind_group: Option<wgpu::BindGroup>,
    pub(crate) msaa_texture: Option<(wgpu::Texture, wgpu::TextureView, u32, u32)>,
    pub(crate) depth_texture: Option<(wgpu::Texture, wgpu::TextureView, u32, u32)>,
    pub(crate) vertex_buffer: Option<(wgpu::Buffer, usize)>,
    pub(crate) tads_vertex_buffer: Option<(wgpu::Buffer, usize)>,
    pub(crate) palette_cache: Option<[[u8; 3]; 256]>,
    pub(crate) shade_table_cache: Option<Option<std::sync::Arc<Vec<u8>>>>,
    pub(crate) object_scratch: GpuObjectScratch,
    pub(crate) object_opaque_bytes: Vec<u8>,
    pub(crate) object_translucent_bytes: Vec<u8>,
    pub(crate) object_post_opaque_bytes: Vec<u8>,
    pub(crate) object_post_translucent_bytes: Vec<u8>,
}

/// Padded intermediate maximum-height mip: each texel is the maximum height
/// field over the corner lattice of its 2^shift x 2^shift cell footprint
/// plus one lattice step in each axis, so the bilinear surface anywhere
/// inside the footprint can never exceed it. The refinement loop skips
/// level-0 height samples whose ray height is provably above this bound.
/// Stored as (height << 8) so the shader decodes it through the same
/// terrain_height conversion as level 0.
pub(crate) fn padded_intermediate_mip(
    level0: &[cg_render::TerrainCell],
    size: usize,
    shift: u32,
) -> Vec<u32> {
    let int_size = (size >> shift).max(1);
    let footprint = 1usize << shift;
    let mut padded = vec![0u32; int_size * int_size];
    for z in 0..int_size {
        for x in 0..int_size {
            let base_x = x << shift;
            let base_z = z << shift;
            let mut max_height = 0u32;
            for dz in 0..=footprint {
                for dx in 0..=footprint {
                    let lattice_x = (base_x + dx) & (size - 1);
                    let lattice_z = (base_z + dz) & (size - 1);
                    let height = level0[lattice_z * size + lattice_x].raw() >> 8;
                    if height > max_height {
                        max_height = height;
                    }
                }
            }
            padded[z * int_size + x] = max_height << 8;
        }
    }
    padded
}

impl GpuWorldRenderer {
    const TERRAIN_SHADER: &'static str = r#"
struct CameraUniforms {
    camera: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    fog: vec4<f32>,
    sky: vec4<f32>,
    misc: vec4<f32>,
    light: vec4<f32>,
    cloud: vec4<f32>,
    detail: vec4<f32>,
    aperture: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: CameraUniforms;
@group(0) @binding(1) var terrain_tex: texture_2d<u32>;
@group(0) @binding(2) var palette_tex: texture_2d<f32>;
@group(0) @binding(4) var shade_tex: texture_2d<u32>;
@group(0) @binding(5) var detail16_tex: texture_2d<u32>;
@group(0) @binding(6) var detail4_tex: texture_2d<u32>;
@group(0) @binding(7) var detail2_tex: texture_2d<u32>;
@group(0) @binding(8) var detail_zero_tex: texture_2d<u32>;
@group(0) @binding(9) var blend_tex: texture_2d<u32>;
@group(0) @binding(10) var cloud_tex: texture_2d<u32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var position = vec2<f32>(-1.0, -1.0);
    if vertex_index == 1u {
        position = vec2<f32>(3.0, -1.0);
    } else if vertex_index == 2u {
        position = vec2<f32>(-1.0, 3.0);
    }
    var out: VertexOutput;
    out.position = vec4<f32>(position, 0.0, 1.0);
    out.uv = position;
    return out;
}

fn terrain_height(packed: u32) -> f32 {
    return f32((packed >> 8u) * 32u) / 524288.0;
}

fn palette_color(index: u32) -> vec3<f32> {
    return textureLoad(palette_tex, vec2<i32>(i32(index), 0), 0).rgb;
}

fn linear_output(color: vec3<f32>) -> vec3<f32> {
    if uniforms.misc.x > 0.5 {
        return pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
    }
    return color;
}

fn coarse_terrain_height(x: i32, z: i32) -> f32 {
    let dims = textureDimensions(terrain_tex);
    let level0_size = i32(dims.y);
    let scale = i32(uniforms.misc.y);
    let coarse_size = level0_size / scale;
    let sx = level0_size + i32(u32(x) & u32(coarse_size - 1));
    let sz = i32(u32(z) & u32(coarse_size - 1));
    let packed = textureLoad(terrain_tex, vec2<i32>(sx, sz), 0).r;
    return terrain_height(packed);
}

// Padded maximum-height bound from the intermediate mip annex. Each texel
// covers a 2^shift x 2^shift level-0 cell footprint plus one lattice step of
// padding in each axis, so the bilinear surface inside the footprint can
// never exceed it. Layout: x offset is level-0 side plus coarse annex side.
fn intermediate_terrain_bound(x: i32, z: i32) -> f32 {
    let dims = textureDimensions(terrain_tex);
    let level0_size = i32(dims.y);
    let scale = i32(uniforms.misc.y);
    let coarse_size = level0_size / scale;
    let int_size = level0_size >> u32(uniforms.detail.z);
    let sx = level0_size + coarse_size + (x & (int_size - 1));
    let sz = z & (int_size - 1);
    let packed = textureLoad(terrain_tex, vec2<i32>(sx, sz), 0).r;
    return terrain_height(packed);
}

fn terrain_packed(x: i32, z: i32) -> u32 {
    let dims = textureDimensions(terrain_tex);
    // The texture is wider than the square level-0 field because the coarse
    // maximum-height mip is packed into a right-hand annex. Use dims.y (the
    // level-0 side), never dims.x, for toroidal level-0 wrapping.
    let sx = i32(u32(x) & (dims.y - 1u));
    let sz = i32(u32(z) & (dims.y - 1u));
    return textureLoad(terrain_tex, vec2<i32>(sx, sz), 0).r;
}

fn terrain_sample_height_color(x: i32, z: i32) -> vec4<f32> {
    let packed = terrain_packed(x, z);
    let height = terrain_height(packed);
    let color_index = packed & 255u;
    return vec4<f32>(palette_color(color_index), height);
}

fn terrain_cell_height(x: i32, z: i32) -> f32 {
    return terrain_height(terrain_packed(x, z));
}

fn terrain_cell_color(x: i32, z: i32) -> vec3<f32> {
    return palette_color(terrain_packed(x, z) & 255u);
}

fn terrain_bilinear_height(point: vec2<f32>) -> f32 {
    let x0 = i32(floor(point.x));
    let z0 = i32(floor(point.y));
    let frac_x = fract(point.x);
    let frac_z = fract(point.y);
    let height_00 = terrain_cell_height(x0, z0);
    let height_10 = terrain_cell_height(x0 + 1, z0);
    let height_01 = terrain_cell_height(x0, z0 + 1);
    let height_11 = terrain_cell_height(x0 + 1, z0 + 1);
    return mix(mix(height_00, height_10, frac_x), mix(height_01, height_11, frac_x), frac_z);
}

fn terrain_bilinear_color(point: vec2<f32>) -> vec3<f32> {
    let x0 = i32(floor(point.x));
    let z0 = i32(floor(point.y));
    let frac_x = fract(point.x);
    let frac_z = fract(point.y);
    let color_00 = terrain_cell_color(x0, z0);
    let color_10 = terrain_cell_color(x0 + 1, z0);
    let color_01 = terrain_cell_color(x0, z0 + 1);
    let color_11 = terrain_cell_color(x0 + 1, z0 + 1);
    return mix(mix(color_00, color_10, vec3<f32>(frac_x)), mix(color_01, color_11, vec3<f32>(frac_x)), vec3<f32>(frac_z));
}

fn terrain_surface_normal_at(point: vec2<f32>) -> vec3<f32> {
    let left = terrain_bilinear_height(point + vec2<f32>(-0.5, 0.0));
    let right = terrain_bilinear_height(point + vec2<f32>(0.5, 0.0));
    let nearer = terrain_bilinear_height(point + vec2<f32>(0.0, -0.5));
    let farther = terrain_bilinear_height(point + vec2<f32>(0.0, 0.5));
    return normalize(vec3<f32>(left - right, nearer - farther, 1.0));
}

fn detail_noise(point: vec2<f32>) -> f32 {
    let cell = vec2<u32>(u32(floor(point.x * 8.0)), u32(floor(point.y * 8.0)));
    var hash = cell.x * 1664525u + cell.y * 1013904223u;
    hash = hash ^ (hash >> 16u);
    hash = hash * 2246822519u;
    hash = hash ^ (hash >> 13u);
    return f32(hash & 255u) / 255.0;
}

fn detail_entry(character: u32, sample_index: u32, cache_size: u32) -> u32 {
    if cache_size == 16u {
        let linear = character * 256u + sample_index;
        return textureLoad(
            detail16_tex,
            vec2<i32>(i32(linear & 255u), i32(linear >> 8u)),
            0
        ).r;
    }
    if cache_size == 4u {
        let linear = character * 16u + sample_index;
        return textureLoad(
            detail4_tex,
            vec2<i32>(i32(linear & 63u), i32(linear >> 6u)),
            0
        ).r;
    }
    let linear = character * 4u + sample_index;
    return textureLoad(
        detail2_tex,
        vec2<i32>(i32(linear & 31u), i32(linear >> 5u)),
        0
    ).r;
}

fn rotl32(value: u32, shift: u32) -> u32 {
    return (value << shift) | (value >> (32u - shift));
}

fn rotl8(value: u32, shift: u32) -> u32 {
    let masked = value & 255u;
    return ((masked << shift) | (masked >> (8u - shift))) & 255u;
}

fn detail_hash(cache_size: u32, x_lattice: u32, z_lattice: u32) -> u32 {
    if cache_size == 16u {
        return rotl32(z_lattice, 6u) & 255u;
    }
    if cache_size == 4u {
        let x_hash = rotl32(x_lattice, 4u) & 255u;
        let z_hash = rotl8(rotl32(z_lattice, 4u), 4u);
        return z_hash ^ x_hash;
    }
    let x_hash = rotl32(x_lattice, 3u) & 255u;
    let z_hash = rotl8(rotl32(z_lattice, 3u), 3u);
    return z_hash ^ x_hash;
}

// The packed midpoint operation used by the oracle cache builders. The high
// bytes average arithmetically; the low color byte instead passes through the
// palette-pair nearest-color table. Byte one is the block position hash.
fn cache_packed_half(first_packed: u32, second_packed: u32, hash: u32) -> u32 {
    let first_low = first_packed & 255u;
    let summed = first_packed + second_packed;
    let second_low = ((summed & 255u) + 256u - first_low) & 255u;
    let with_second_low = (summed & 0xffffff00u) | second_low;
    let halved = with_second_low >> 1u;
    let color = textureLoad(
        blend_tex,
        vec2<i32>(i32(first_low), i32(second_low)),
        0
    ).r;
    return (halved & 0xffff0000u) | (hash << 8u) | color;
}

fn cache_half_ordered(first_packed: u32, second_packed: u32, hash: u32, reverse: bool) -> u32 {
    if reverse {
        return cache_packed_half(second_packed, first_packed, hash);
    }
    return cache_packed_half(first_packed, second_packed, hash);
}

// Evaluate only the dependency chain needed for one horizontal lattice
// sample. The oracle's vertical corner seeds repeat, so vertical midpoint
// passes are identity up to duplicate palette indices; row parity selects the
// forward/reversed operand orders proven in the 16x16 builder.
fn expand16_pre_detail(current: u32, next: u32, hash: u32, row: u32, sample_x: u32) -> u32 {
    if sample_x == 0u {
        return current;
    }
    if sample_x == 15u {
        return next;
    }
    let even_row = (row & 1u) == 0u;
    let v8 = cache_packed_half(current, next, hash);
    if sample_x == 8u {
        return v8;
    }
    if sample_x < 8u {
        let v4 = cache_packed_half(v8, current, hash);
        if sample_x == 4u {
            return v4;
        }
        if sample_x < 4u {
            let v2 = cache_packed_half(current, v4, hash);
            if sample_x == 2u {
                return v2;
            }
            if sample_x < 2u {
                return cache_half_ordered(current, v2, hash, even_row);
            }
            return cache_half_ordered(v4, v2, hash, even_row);
        }
        var v6: u32;
        if even_row {
            v6 = cache_packed_half(v8, v4, hash);
        } else {
            v6 = cache_packed_half(v4, v8, hash);
        }
        if sample_x == 6u {
            return v6;
        }
        if sample_x < 6u {
            return cache_half_ordered(v4, v6, hash, even_row);
        }
        return cache_half_ordered(v8, v6, hash, even_row);
    }
    let v12 = cache_packed_half(v8, next, hash);
    if sample_x == 12u {
        return v12;
    }
    if sample_x < 12u {
        var v10: u32;
        if even_row {
            v10 = cache_packed_half(v8, v12, hash);
        } else {
            v10 = cache_packed_half(v12, v8, hash);
        }
        if sample_x == 10u {
            return v10;
        }
        if sample_x < 10u {
            return cache_half_ordered(v8, v10, hash, even_row);
        }
        return cache_half_ordered(v12, v10, hash, even_row);
    }
    var v14: u32;
    if even_row {
        v14 = cache_packed_half(v12, next, hash);
    } else {
        v14 = cache_packed_half(next, v12, hash);
    }
    if sample_x == 14u {
        return v14;
    }
    return cache_half_ordered(v12, v14, hash, even_row);
}

fn expand4_pre_detail(current: u32, next: u32, hash: u32, sample_x: u32) -> u32 {
    if sample_x == 0u {
        return current;
    }
    let v2 = cache_packed_half(current, next, hash);
    if sample_x == 2u {
        return v2;
    }
    if sample_x == 1u {
        return cache_packed_half(v2, current, hash);
    }
    return cache_packed_half(v2, next, hash);
}

fn expand2_pre_detail(current: u32, next: u32, hash: u32, row: u32, sample_x: u32) -> u32 {
    if sample_x == 0u {
        return current;
    }
    if row == 0u {
        return cache_packed_half(current, next, hash);
    }
    return cache_packed_half(next, current, hash);
}

// Oracle negative-mip cache detail application. The dependency-chain
// expansion above reproduces the midpoint lattice shape that affects the
// sampled pre-detail height/color without paying for the full cache block in
// every fragment; the real character-detail atlases, final zeroing entries,
// primary shade table, and palette-pair blend table then apply as they do in
// the software renderer.
fn terrain_detail_index(point: vec2<f32>, planar_depth: f32) -> u32 {
    let cell_x = i32(floor(point.x));
    let cell_z = i32(floor(point.y));
    // The oracle signed ray-mip ladder is distance-octave based, independent
    // of output resolution: states -5/-4 use the 16x16 cache, -3/-2 the 4x4
    // cache, and -1 the 2x2 cache. uniforms.detail.x is already scaled by the
    // Terrain Distance preset, so these oracle fractions move outward by the
    // user-selected range multiplier rather than by a hidden GPU-only constant.
    let mip0 = max(uniforms.detail.x, 1.0);
    var cache_size = 16u;
    if planar_depth >= mip0 * 0.0625 {
        cache_size = 4u;
    }
    if planar_depth >= mip0 * 0.25 {
        cache_size = 2u;
    }
    // The oracle march lattice uses raw world units shifted left three, so
    // one terrain cell is 2^22 units. Its negative-mip sample index is not a
    // simple fractional subcell: builders rotate the dword coordinate and
    // mask the low byte. Reproducing that bit pattern is what breaks up the
    // otherwise obvious per-cell tiling of the detail atlas.
    let x_lattice = (u32(cell_x) << 22u) + u32(fract(point.x) * 4194304.0);
    let z_lattice = (u32(cell_z) << 22u) + u32(fract(point.y) * 4194304.0);
    var rotation = 14u;
    if cache_size == 4u {
        rotation = 12u;
    } else if cache_size == 2u {
        rotation = 11u;
    }
    let lattice_x = rotl32(x_lattice, rotation) & 255u;
    let lattice_z = rotl32(z_lattice, rotation) & 255u;
    let sample_x = lattice_x & (cache_size - 1u);
    let sample_z = lattice_z & (cache_size - 1u);
    let sample_index = sample_z * cache_size + sample_x;

    let packed = terrain_packed(cell_x, cell_z);
    let character = (packed >> 8u) & 255u;
    let zeroed = textureLoad(detail_zero_tex, vec2<i32>(i32(character), 0), 0).r;
    let next_packed = terrain_packed(cell_x + 1, cell_z);
    let next_character = (next_packed >> 8u) & 255u;
    let next_zeroed = textureLoad(detail_zero_tex, vec2<i32>(i32(next_character), 0), 0).r;
    let hash = detail_hash(cache_size, x_lattice, z_lattice);
    let seed_lane_mask = 0xffff00ffu;
    let current_seed = ((packed - zeroed) & seed_lane_mask) | (hash << 8u);
    let next_seed = ((next_packed - next_zeroed) & seed_lane_mask) | (hash << 8u);
    var pre_detail = current_seed;
    if cache_size == 16u {
        pre_detail = expand16_pre_detail(current_seed, next_seed, hash, sample_z, sample_x);
    } else if cache_size == 4u {
        pre_detail = expand4_pre_detail(current_seed, next_seed, hash, sample_x);
    } else {
        pre_detail = expand2_pre_detail(current_seed, next_seed, hash, sample_z, sample_x);
    }

    let entry = detail_entry(character, sample_index, cache_size);
    let original_low = pre_detail & 255u;
    let post_add = (pre_detail & 0xffff0000u) + entry;
    let post_low = post_add & 255u;
    let post_byte1 = (post_add >> 8u) & 255u;
    if (post_byte1 & 128u) == 0u {
        let shade_row = min(post_byte1, 63u);
        let shaded = textureLoad(
            shade_tex,
            vec2<i32>(i32(original_low), i32(shade_row)),
            0
        ).r;
        if post_low == 0u {
            return shaded;
        }
        return textureLoad(blend_tex, vec2<i32>(i32(shaded), i32(post_low)), 0).r;
    }
    return post_low;
}

struct FragmentOutput {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

fn sky_output(direction: vec3<f32>, camera: vec3<f32>) -> FragmentOutput {
    let ramp = clamp(direction.z * 2.2, 0.0, 1.0) * 15.0;
    let level = 1u + u32(floor(ramp));
    let next_level = min(level + 1u, 16u);
    let blend = fract(ramp);
    let sky = mix(palette_color(level), palette_color(next_level), vec3<f32>(blend));
    var out: FragmentOutput;
    out.color = vec4<f32>(linear_output(sky), 1.0);
    out.depth = 1.0;
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> FragmentOutput {
    let direction = normalize(
        uniforms.forward.xyz +
        uniforms.right.xyz * (input.uv.x / uniforms.right.w) +
        uniforms.up.xyz * ((input.uv.y - uniforms.aperture.x) / uniforms.up.w)
    );
    let camera = uniforms.camera.xyz;
    let max_distance = uniforms.camera.w;
    let forward_cos = max(dot(direction, uniforms.forward.xyz), 0.05);
    let max_ray_distance = max_distance / forward_cos;

    // March the conservative maximum-height mip first. A coarse cell can be
    // skipped only when the whole ray segment is above every fine cell in its
    // footprint; candidate spans are then refined at level zero. This keeps
    // near occlusion exact enough for objects while avoiding hundreds of
    // full-resolution DDA steps per pixel at the horizon.
    let inv_scale = 1.0 / uniforms.misc.y;
    let scaled_camera = camera.xy * vec2<f32>(inv_scale);
    let scaled_direction = direction.xy * vec2<f32>(inv_scale);
    var cell_x = i32(floor(scaled_camera.x));
    var cell_z = i32(floor(scaled_camera.y));
    var step_x = 0;
    var step_z = 0;
    var delta_x = 1.0e30;
    var delta_z = 1.0e30;
    var next_x = 1.0e30;
    var next_z = 1.0e30;
    if scaled_direction.x > 0.000001 {
        step_x = 1;
        delta_x = 1.0 / scaled_direction.x;
        next_x = (f32(cell_x + 1) - scaled_camera.x) / scaled_direction.x;
    } else if scaled_direction.x < -0.000001 {
        step_x = -1;
        delta_x = -1.0 / scaled_direction.x;
        next_x = (scaled_camera.x - f32(cell_x)) / -scaled_direction.x;
    }
    if scaled_direction.y > 0.000001 {
        step_z = 1;
        delta_z = 1.0 / scaled_direction.y;
        next_z = (f32(cell_z + 1) - scaled_camera.y) / scaled_direction.y;
    } else if scaled_direction.y < -0.000001 {
        step_z = -1;
        delta_z = -1.0 / scaled_direction.y;
        next_z = (scaled_camera.y - f32(cell_z)) / -scaled_direction.y;
    }

    var t_enter = 0.0;
    if direction.z > 0.0 && camera.z > uniforms.light.w {
        return sky_output(direction, camera);
    }
    for (var march_step = 0; march_step < 512; march_step = march_step + 1) {
        if t_enter > max_ray_distance {
            break;
        }
        let height = coarse_terrain_height(cell_x, cell_z);
        let t_exit = min(min(next_x, next_z), max_ray_distance);
        let z_enter = camera.z + direction.z * t_enter;
        if direction.z > 0.0 && z_enter > uniforms.light.w {
            break;
        }
        let z_exit = camera.z + direction.z * t_exit;
        if min(z_enter, z_exit) <= height {
            var refined = false;
            var hit_t = t_enter;
            var previous_t = t_enter;
            let start_pos = camera + direction * t_enter;
            let start_height = terrain_bilinear_height(start_pos.xy);
            if start_pos.z <= start_height {
                refined = true;
                hit_t = t_enter;
            } else {
                // Conservative intermediate-mip rejection. A sample whose ray
                // height exceeds the padded maximum height of its mip cell is
                // a proven non-hit: the bilinear surface there can never
                // reach the ray. Skipping its level-0 evaluation cannot
                // change the output - the lattice positions, first-hit index,
                // and bisection interval are identical because previous_t is
                // still advanced for every skipped sample exactly as the
                // unevaluated original did. The small epsilon covers f32
                // rounding inside the bilinear mixes; it only ever reduces
                // rejection, never correctness.
                let int_shift = u32(uniforms.detail.z);
                let rejection_enabled = uniforms.detail.w > 0.5;
                var last_mx = 0;
                var last_mz = 0;
                var last_bound = 0.0;
                var have_bound = false;
                for (var step = 1; step <= 24; step = step + 1) {
                    let sample_t = t_enter + (t_exit - t_enter) * f32(step) / 24.0;
                    let pos = camera + direction * sample_t;
                    var evaluate = true;
                    if rejection_enabled {
                        let mip_x = i32(floor(pos.x)) >> int_shift;
                        let mip_z = i32(floor(pos.y)) >> int_shift;
                        if !have_bound || mip_x != last_mx || mip_z != last_mz {
                            last_bound = intermediate_terrain_bound(mip_x, mip_z);
                            last_mx = mip_x;
                            last_mz = mip_z;
                            have_bound = true;
                        }
                        evaluate = pos.z <= last_bound + 0.001;
                    }
                    if evaluate {
                        let sample_height = terrain_bilinear_height(pos.xy);
                        if pos.z <= sample_height {
                            var low = previous_t;
                            var high = sample_t;
                            for (var iteration = 0; iteration < 6; iteration = iteration + 1) {
                                let middle = (low + high) * 0.5;
                                let middle_pos = camera + direction * middle;
                                let middle_height = terrain_bilinear_height(middle_pos.xy);
                                if middle_pos.z <= middle_height {
                                    high = middle;
                                } else {
                                    low = middle;
                                }
                            }
                            hit_t = high;
                            refined = true;
                            break;
                        }
                    }
                    previous_t = sample_t;
                }
            }
            if refined {
                let hit = camera + direction * hit_t;
                let planar_depth = dot(hit - camera, uniforms.forward.xyz);
                let distance_mix = clamp(planar_depth / max_distance, 0.0, 1.0);
                let fog_amount = 0.0;
                let normal = terrain_surface_normal_at(hit.xy);
                let diffuse = max(dot(normal, uniforms.light.xyz), 0.0);
                let macro_color = terrain_bilinear_color(hit.xy);
                // Close-range oracle terrain uses character-detail atlases at
                // negative ray mips. When the mission tables are resident, use
                // their palette output directly rather than multiplying it by
                // the approximate smooth-surface light: the detail entries
                // already carry the oracle shade/blend row behavior. Synthetic
                // test terrain without detail tables keeps the older procedural
                // grain fallback.
                let detail_cutoff = max(uniforms.detail.y, 1.0);
                var detail_strength = 0.0;
                if planar_depth < detail_cutoff {
                    detail_strength = 1.0 - smoothstep(
                        detail_cutoff * 0.75,
                        detail_cutoff,
                        planar_depth
                    );
                }
                let macro_lit = macro_color * (0.62 + 0.38 * diffuse);
                var detailed_color = macro_lit;
                if uniforms.misc.z > 0.5 {
                    if detail_strength > 0.001 {
                        let detail_index = terrain_detail_index(hit.xy, planar_depth);
                        let oracle_detail = palette_color(detail_index);
                        detailed_color = mix(macro_lit, oracle_detail, detail_strength);
                    }
                } else {
                    let grain = 0.86 + 0.28 * detail_noise(hit.xy);
                    detailed_color = macro_color * mix(1.0, grain, detail_strength)
                        * (0.62 + 0.38 * diffuse);
                }
                let lit = detailed_color;
                let shaded = mix(lit, uniforms.fog.rgb, fog_amount);
                var out: FragmentOutput;
                out.color = vec4<f32>(linear_output(shaded), 1.0);
                out.depth = clamp(planar_depth / uniforms.forward.w, 0.0, 1.0);
                return out;
            }
        }
        if next_x < next_z {
            t_enter = next_x;
            next_x = next_x + delta_x;
            cell_x = cell_x + step_x;
        } else {
            t_enter = next_z;
            next_z = next_z + delta_z;
            cell_z = cell_z + step_z;
        }
    }
    return sky_output(direction, camera);
}
"#;

    const OBJECT_SHADER: &'static str = r#"
struct CameraUniforms {
    camera: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    fog: vec4<f32>,
    sky: vec4<f32>,
    misc: vec4<f32>,
    light: vec4<f32>,
    cloud: vec4<f32>,
    detail: vec4<f32>,
    aperture: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: CameraUniforms;
@group(0) @binding(2) var palette_tex: texture_2d<f32>;
@group(0) @binding(3) var object_tex: texture_2d<u32>;
@group(0) @binding(4) var shade_tex: texture_2d<u32>;

fn palette_color(index: u32) -> vec3<f32> {
    return textureLoad(palette_tex, vec2<i32>(i32(index), 0), 0).rgb;
}

fn shade_palette_color(row_f: f32, source_index: u32) -> vec3<f32> {
    let row = clamp(i32(floor(row_f)), 0, 63);
    let column = clamp(i32(source_index), 0, 255);
    let shaded = textureLoad(shade_tex, vec2<i32>(column, row), 0).r;
    return palette_color(shaded);
}

fn linear_output(color: vec3<f32>) -> vec3<f32> {
    if uniforms.misc.x > 0.5 {
        return pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
    }
    return color;
}

// Approximate one primary-shade-table row applied to the existing framebuffer.
// Row 0x20 is identity, lower rows dim toward black, and upper rows haze
// toward the mission fog color. GPU render passes cannot read the destination
// as a palette index, so source-over alpha is the closest compositing model.
fn shade_filter_approx(row_f: f32) -> vec4<f32> {
    let row = clamp(row_f, 0.0, 63.0);
    let delta = abs(row - 32.0);
    let weight = max(delta * 8.0 - 1.0, 0.0) / 255.0;
    if weight <= 0.002 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    if row < 32.0 {
        return vec4<f32>(0.0, 0.0, 0.0, weight);
    }
    return vec4<f32>(uniforms.fog.rgb, weight);
}

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) atlas: vec4<f32>,
    @location(4) params: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(linear) color: vec4<f32>,
    @location(1) depth: f32,
    // GPU presentation deliberately uses perspective-correct UVs. The oracle
    // approximated perspective by recursively splitting affine triangles;
    // hardware interpolation gives the same large-polygon curvature without
    // the bent wall/roof artifacts users see at high resolutions.
    @location(2) uv: vec2<f32>,
    @location(3) atlas: vec4<f32>,
    @location(4) params: vec2<f32>,
}

@vertex
fn vs_main(input: VertexInput) -> VertexOutput {
    let z = input.position.z;
    var out: VertexOutput;
    out.position = vec4<f32>(
        input.position.x * uniforms.right.w,
        input.position.y * uniforms.up.w + uniforms.aperture.x * z,
        z * z / uniforms.forward.w,
        z
    );
    out.color = input.color;
    out.depth = input.position.z;
    out.uv = input.uv;
    out.atlas = input.atlas;
    out.params = input.params;
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    var base = vec3<f32>(0.0);
    var alpha = input.color.a;
    var texel_nonzero = false;
    // Effect flipbook primitives are raw palette artwork in the oracle
    // ordnance pass, not object-lighting rows. A negative row is the GPU
    // vertex contract for that unlit/no-fog effect path.
    let unlit_effect = input.color.r < -0.5;
    let shade_row = max(input.color.r, 0.0);
    if input.params.x > 0.5 {
        // Original 3DO UVs are 16.16 texture repetitions. Fract after
        // interpolation preserves the affine wrap points; the atlas rect then
        // maps that local coordinate into the shelf-packed copy.
        let local = input.uv - floor(input.uv);
        let texel_position = input.atlas.xy + local * input.atlas.zw;
        let texel = textureLoad(
            object_tex,
            vec2<i32>(i32(floor(texel_position.x)), i32(floor(texel_position.y))),
            0
        ).r;
        if input.params.y > 0.5 {
            // Hi-color faces are shade-table row images in the oracle, not
            // colors. Rotor blur is mostly identity row 0x20 with darker edge
            // rows, so treating the bytes as simple opacity manufactures a
            // solid disc; key the coverage off distance from the identity row.
            let filter_approx = shade_filter_approx(f32(texel));
            if filter_approx.a <= 0.002 {
                discard;
            }
            base = filter_approx.rgb;
            alpha = filter_approx.a;
        } else {
            texel_nonzero = texel != 0u;
            if !texel_nonzero && input.color.b <= 0.5 {
                discard;
            }
            if texel_nonzero {
                if unlit_effect {
                    base = palette_color(texel);
                } else {
                    base = shade_palette_color(shade_row, texel);
                }
            }
        }
    } else {
        let source_index = u32(floor(input.color.g + 0.5));
        if unlit_effect {
            base = palette_color(source_index);
        } else {
            base = shade_palette_color(shade_row, source_index);
        }
    }
    // Class 0x100 is a filter family, not palette-pair translucency. Nonzero
    // texels select their filtered source color; zero texels (and flat faces)
    // filter the existing background through the same lighting row.
    if input.color.b > 0.5 && input.params.y <= 0.5 {
        let textured_source = input.params.x > 0.5 && texel_nonzero;
        if textured_source {
            alpha = 1.0;
        } else {
            let filter_approx = shade_filter_approx(shade_row);
            if filter_approx.a <= 0.002 {
                discard;
            }
            base = filter_approx.rgb;
            alpha = filter_approx.a;
        }
    }
    let distance_mix = clamp(input.depth / uniforms.camera.w, 0.0, 1.0);
    let fog_amount = 0.0;
    let shaded = mix(base, uniforms.fog.rgb, fog_amount);
    return vec4<f32>(linear_output(shaded), alpha);
}
"#;

    // Full-screen translucent cloud-plane composite. This runs after terrain
    // and ordinary object geometry, then ordnance/precipitation/flare imagery
    // is layered over it in the post-cloud object passes. The plane depth-tests
    // against the shared terrain/object depth buffer but intentionally does not
    // write depth; post-cloud effects therefore retain oracle painter order
    // rather than being physically occluded by the translucent plane.
    const CLOUD_SHADER: &'static str = r#"
struct CameraUniforms {
    camera: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    fog: vec4<f32>,
    sky: vec4<f32>,
    misc: vec4<f32>,
    light: vec4<f32>,
    cloud: vec4<f32>,
    detail: vec4<f32>,
    aperture: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: CameraUniforms;
@group(0) @binding(10) var cloud_tex: texture_2d<u32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

struct FragmentOutput {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0)
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0)
    );
    var out: VertexOutput;
    out.position = vec4<f32>(positions[vertex_index], 0.0, 1.0);
    out.uv = uvs[vertex_index];
    return out;
}

fn linear_output(color: vec3<f32>) -> vec3<f32> {
    if uniforms.misc.x > 0.5 {
        return pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
    }
    return color;
}

fn cloud_shade_filter(row_f: f32) -> vec4<f32> {
    let row = clamp(row_f, 0.0, 63.0);
    let delta = abs(row - 32.0);
    let weight = max(delta * 5.0 - 1.0, 0.0) / 255.0;
    if weight <= 0.002 {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    if row < 32.0 {
        return vec4<f32>(0.0, 0.0, 0.0, weight);
    }
    return vec4<f32>(uniforms.fog.rgb, weight);
}

fn no_cloud_output() -> FragmentOutput {
    var out: FragmentOutput;
    out.color = vec4<f32>(0.0);
    out.depth = 1.0;
    return out;
}

@fragment
fn fs_main(input: VertexOutput) -> FragmentOutput {
    if uniforms.cloud.y <= 0.5 {
        return no_cloud_output();
    }
    let direction = normalize(
        uniforms.forward.xyz +
        uniforms.right.xyz * (input.uv.x / uniforms.right.w) +
        uniforms.up.xyz * ((input.uv.y - uniforms.aperture.x) / uniforms.up.w)
    );
    if abs(direction.z) <= 0.00001 {
        return no_cloud_output();
    }
    let camera = uniforms.camera.xyz;
    let plane_t = (uniforms.cloud.x - camera.z) / direction.z;
    if plane_t <= 0.0 {
        return no_cloud_output();
    }
    let pos = camera + direction * plane_t;
    let planar_depth = max(dot(pos - camera, uniforms.forward.xyz), 0.0);
    if planar_depth >= uniforms.forward.w {
        return no_cloud_output();
    }
    let oracle_u = planar_depth * 32.0;
    let mip = u32(clamp(
        floor(oracle_u / (max(uniforms.cloud.z, 1.0) * 16.0)),
        0.0,
        uniforms.cloud.w,
    ));
    // Oracle cloud positions are raw world units multiplied by 32 before
    // the high-bit texture-index extraction (`position*4` after the
    // camera/ray positions are already scaled by eight). With 2^19 raw
    // units per terrain cell and a 512-wide level-0 texture, one level-0
    // texel spans half a terrain cell; mip levels double that span.
    let texel_scale = 2.0 / exp2(f32(mip));
    let level_size = max(i32(u32(uniforms.cloud.z) >> mip), 1);
    let cell_x = i32(floor(pos.x * texel_scale)) & (level_size - 1);
    let cell_z = i32(floor(pos.y * texel_scale)) & (level_size - 1);
    let texel = textureLoad(cloud_tex, vec2<i32>(cell_x, cell_z), i32(mip)).r;
    let cloud_filter = cloud_shade_filter(f32(texel));
    if cloud_filter.a <= 0.002 {
        return no_cloud_output();
    }
    var out: FragmentOutput;
    out.color = vec4<f32>(linear_output(cloud_filter.rgb), cloud_filter.a);
    out.depth = clamp(planar_depth / uniforms.forward.w, 0.0, 1.0);
    return out;
}
"#;

    // Full-screen sun-glare composite. The oracle applies the flare glare row
    // as a whole-viewport shade-table remap after world/object rendering. GPU
    // passes cannot read back the destination as a palette index, so this
    // source-over fog-colored layer uses the same row-to-alpha approximation
    // as the object hi-color filter path.
    const GLARE_SHADER: &'static str = r#"
struct CameraUniforms {
    camera: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    forward: vec4<f32>,
    fog: vec4<f32>,
    sky: vec4<f32>,
    misc: vec4<f32>,
    light: vec4<f32>,
    cloud: vec4<f32>,
    detail: vec4<f32>,
    aperture: vec4<f32>,
}
@group(0) @binding(0) var<uniform> uniforms: CameraUniforms;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0)
    );
    var out: VertexOutput;
    out.position = vec4<f32>(positions[vertex_index], 0.0, 1.0);
    return out;
}

fn linear_output(color: vec3<f32>) -> vec3<f32> {
    if uniforms.misc.x > 0.5 {
        return pow(max(color, vec3<f32>(0.0)), vec3<f32>(2.2));
    }
    return color;
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let row = clamp(uniforms.aperture.y, 0.0, 63.0);
    let weight = max((row - 32.0) * 8.0 - 1.0, 0.0) / 255.0;
    if row <= 32.0 || weight <= 0.002 {
        discard;
    }
    return vec4<f32>(linear_output(uniforms.fog.rgb), weight);
}
"#;

    const FXAA_SHADER: &'static str = r#"
@group(0) @binding(0) var world_tex: texture_2d<f32>;
@group(0) @binding(1) var world_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: VertexOutput;
    out.position = vec4<f32>(positions[vertex_index], 0.0, 1.0);
    out.uv = uvs[vertex_index];
    return out;
}

fn luma(color: vec3<f32>) -> f32 {
    return dot(color, vec3<f32>(0.299, 0.587, 0.114));
}

fn world_sample(uv: vec2<f32>) -> vec4<f32> {
    return textureSample(world_tex, world_sampler, uv);
}

// FXAA edge reconstruction. The world image is the only input texture, so
// cockpit/HUD/menu pixels composited later retain their indexed sharpness.
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(world_tex));
    let texel = 1.0 / size;
    let uv = in.uv;

    let center = world_sample(uv);
    let nw = world_sample(uv + vec2<f32>(-texel.x, -texel.y)).rgb;
    let ne = world_sample(uv + vec2<f32>(texel.x, -texel.y)).rgb;
    let sw = world_sample(uv + vec2<f32>(-texel.x, texel.y)).rgb;
    let se = world_sample(uv + vec2<f32>(texel.x, texel.y)).rgb;
    let rgb_m = center.rgb;

    let luma_nw = luma(nw);
    let luma_ne = luma(ne);
    let luma_sw = luma(sw);
    let luma_se = luma(se);
    let luma_m = luma(rgb_m);
    let luma_min = min(luma_m, min(min(luma_nw, luma_ne), min(luma_sw, luma_se)));
    let luma_max = max(luma_m, max(max(luma_nw, luma_ne), max(luma_sw, luma_se)));
    let range = luma_max - luma_min;
    if range < max(0.0312, luma_max * 0.125) {
        return center;
    }

    var dir = vec2<f32>(
        -((luma_nw + luma_ne) - (luma_sw + luma_se)),
        ((luma_nw + luma_sw) - (luma_ne + luma_se)),
    );
    let dir_reduce = max((luma_nw + luma_ne + luma_sw + luma_se) * 0.03125, 0.0078125);
    let reciprocal = 1.0 / (min(abs(dir.x), abs(dir.y)) + dir_reduce);
    dir = clamp(dir * reciprocal, vec2<f32>(-8.0, -8.0), vec2<f32>(8.0, 8.0)) * texel;

    let rgb_a = 0.5 * (
        world_sample(uv + dir * (1.0 / 3.0 - 0.5)).rgb +
        world_sample(uv + dir * (2.0 / 3.0 - 0.5)).rgb
    );
    let rgb_b = rgb_a * 0.5 + 0.25 * (
        world_sample(uv + dir * -0.5).rgb +
        world_sample(uv + dir * 0.5).rgb
    );
    let luma_b = luma(rgb_b);
    let rgb_out = select(rgb_b, rgb_a, luma_b < luma_min || luma_b > luma_max);
    return vec4<f32>(rgb_out, center.a);
}
"#;

    pub(crate) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        Self::new_with_config(device, format, 1, false)
    }

    pub(crate) fn new_with_sample_count(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> Self {
        Self::new_with_config(device, format, sample_count, false)
    }

    pub(crate) fn new_with_config(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        fxaa_enabled: bool,
    ) -> Self {
        let sample_count = match sample_count {
            2 | 4 => sample_count,
            _ => 1,
        };
        let multisample = wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        };
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("comanche_gpu_world_bind_group_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(176),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("comanche_gpu_world_pipeline_layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let terrain_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("comanche_gpu_terrain_shader"),
            source: wgpu::ShaderSource::Wgsl(Self::TERRAIN_SHADER.into()),
        });
        let object_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("comanche_gpu_object_shader"),
            source: wgpu::ShaderSource::Wgsl(Self::OBJECT_SHADER.into()),
        });
        let cloud_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("comanche_gpu_cloud_shader"),
            source: wgpu::ShaderSource::Wgsl(Self::CLOUD_SHADER.into()),
        });
        let glare_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("comanche_gpu_glare_shader"),
            source: wgpu::ShaderSource::Wgsl(Self::GLARE_SHADER.into()),
        });
        let object_depth_stencil = Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });
        let terrain_depth_stencil = Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        });
        let terrain_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("comanche_gpu_terrain_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &terrain_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: terrain_depth_stencil,
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &terrain_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let object_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: 60,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x3,
                },
                wgpu::VertexAttribute {
                    offset: 12,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 28,
                    shader_location: 2,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: 36,
                    shader_location: 3,
                    format: wgpu::VertexFormat::Float32x4,
                },
                wgpu::VertexAttribute {
                    offset: 52,
                    shader_location: 4,
                    format: wgpu::VertexFormat::Float32x2,
                },
            ],
        };
        let object_color_target = [Some(wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        })];
        let object_opaque_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("comanche_gpu_object_opaque_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &object_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[object_vertex_layout.clone()],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: object_depth_stencil.clone(),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &object_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &object_color_target,
            }),
            multiview_mask: None,
            cache: None,
        });
        let object_transparent_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("comanche_gpu_object_transparent_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &object_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[object_vertex_layout],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &object_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &object_color_target,
            }),
            multiview_mask: None,
            cache: None,
        });
        let cloud_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("comanche_gpu_cloud_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &cloud_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &cloud_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let glare_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("comanche_gpu_glare_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &glare_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: &glare_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let (fxaa_pipeline, fxaa_bind_group_layout, fxaa_sampler) = if fxaa_enabled {
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("comanche_gpu_fxaa_bind_group_layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            multisampled: false,
                            view_dimension: wgpu::TextureViewDimension::D2,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
            });
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("comanche_gpu_fxaa_pipeline_layout"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("comanche_gpu_fxaa_shader"),
                source: wgpu::ShaderSource::Wgsl(Self::FXAA_SHADER.into()),
            });
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("comanche_gpu_fxaa_pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
            cache: None,
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("comanche_gpu_fxaa_sampler"),
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            });
            (Some(pipeline), Some(layout), Some(sampler))
        } else {
            (None, None, None)
        };
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("comanche_gpu_world_uniforms"),
            size: 176,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tads_uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("comanche_gpu_tads_uniforms"),
            size: 176,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let palette_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_palette_texture"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let object_atlas = ObjectTextureAtlas::new(device);
        let object_atlas_view = object_atlas.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shade_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_object_shade_table"),
            size: wgpu::Extent3d {
                width: 256,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let shade_texture_view = shade_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let detail16_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_terrain_detail16"),
            size: wgpu::Extent3d {
                width: 256,
                height: 256,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let detail16_view = detail16_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let detail4_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_terrain_detail4"),
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let detail4_view = detail4_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let detail2_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_terrain_detail2"),
            size: wgpu::Extent3d {
                width: 32,
                height: 32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let detail2_view = detail2_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let detail_zero_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_terrain_detail_zeroed"),
            size: wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let detail_zero_view = detail_zero_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let blend_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_palette_blend_table"),
            size: wgpu::Extent3d {
                width: 256,
                height: 256,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let blend_texture_view = blend_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let cloud_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_cloud_plane"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let cloud_texture_view = cloud_texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            terrain_pipeline,
            object_opaque_pipeline,
            object_transparent_pipeline,
            cloud_pipeline,
            glare_pipeline,
            bind_group_layout,
            uniform_buffer,
            tads_uniform_buffer,
            terrain_texture: None,
            terrain_token: 0,
            terrain_coarse_shift: 0,
            terrain_intermediate_shift: None,
            test_disable_intermediate_rejection: false,
            terrain_max_height: 0.0,
            palette_texture,
            object_atlas,
            object_atlas_view,
            shade_texture,
            shade_texture_view,
            detail16_texture,
            detail16_view,
            detail4_texture,
            detail4_view,
            detail2_texture,
            detail2_view,
            detail_zero_texture,
            detail_zero_view,
            blend_texture,
            blend_texture_view,
            cloud_texture: Some(cloud_texture),
            cloud_texture_view,
            cloud_token: 0,
            terrain_detail_enabled: false,
            srgb_target: format.is_srgb(),
            target_format: format,
            sample_count,
            fxaa_enabled,
            fxaa_pipeline,
            fxaa_bind_group_layout,
            fxaa_sampler,
            world_texture: None,
            bind_group: None,
            tads_bind_group: None,
            msaa_texture: None,
            depth_texture: None,
            vertex_buffer: None,
            tads_vertex_buffer: None,
            palette_cache: None,
            shade_table_cache: None,
            object_scratch: GpuObjectScratch::default(),
            object_opaque_bytes: Vec::new(),
            object_translucent_bytes: Vec::new(),
            object_post_opaque_bytes: Vec::new(),
            object_post_translucent_bytes: Vec::new(),
        }
    }

    pub(crate) fn sample_count(&self) -> u32 {
        self.sample_count
    }

    pub(crate) fn fxaa_enabled(&self) -> bool {
        self.fxaa_enabled
    }

    /// Ensure the offscreen world color target used by the FXAA path. The
    /// world passes render into this texture; only the post-process copy is
    /// directed at the swapchain, so cockpit/HUD overlays stay unfiltered.
    pub(crate) fn ensure_world_texture(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if !self.fxaa_enabled {
            self.world_texture = None;
            return;
        }
        if self
            .world_texture
            .as_ref()
            .is_some_and(|(_, _, _, stored_width, stored_height)| {
                *stored_width == width && *stored_height == height
            })
        {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_world_postprocess_color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("comanche_gpu_fxaa_bind_group"),
            layout: self
                .fxaa_bind_group_layout
                .as_ref()
                .expect("FXAA layout exists when FXAA is enabled"),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(
                        self.fxaa_sampler
                            .as_ref()
                            .expect("FXAA sampler exists when FXAA is enabled"),
                    ),
                },
            ],
        });
        self.world_texture = Some((texture, view, bind_group, width, height));
    }

    /// Composite the completed offscreen world image through FXAA into the
    /// presentation target. With FXAA disabled the world passes already wrote
    /// the target directly and this is a no-op.
    pub(crate) fn present_world(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> Result<(), String> {
        if !self.fxaa_enabled {
            return Ok(());
        }
        let Some(pipeline) = self.fxaa_pipeline.as_ref() else {
            return Err("GPU FXAA pipeline was not created".to_string());
        };
        let Some((_, _, bind_group, _, _)) = self.world_texture.as_ref() else {
            return Err("GPU FXAA world target was not created".to_string());
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("comanche_gpu_fxaa_present_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, bind_group, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }

    pub(crate) fn ensure_clouds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        clouds: Option<&cg_render::CloudLayer>,
    ) {
        let Some(clouds) = clouds.filter(|clouds| clouds.altitude != 0 && !clouds.mips.is_empty()) else {
            return;
        };
        let token = (clouds as *const cg_render::CloudLayer as usize)
            ^ clouds.size.wrapping_shl(1)
            ^ clouds.mips.len().wrapping_shl(20);
        if self.cloud_token == token {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_cloud_plane"),
            size: wgpu::Extent3d {
                width: clouds.size as u32,
                height: clouds.size as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: clouds.mips.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (mip, texels) in clouds.mips.iter().enumerate() {
            let width = (clouds.size >> mip).max(1) as u32;
            if texels.len() >= (width * width) as usize {
                write_u8_texture(queue, &texture, mip as u32, width, width, texels);
            }
        }
        self.cloud_texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.cloud_texture = Some(texture);
        self.cloud_token = token;
    }

    pub(crate) fn ensure_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        terrain: &Terrain,
    ) {
        if self.terrain_token == terrain.cache_token() && self.terrain_texture.is_some() {
            return;
        }
        let size = terrain.size as u32;
        self.terrain_max_height = terrain
            .mips
            .first()
            .and_then(|level| level.iter().map(|cell| cell.raw()).max())
            .map(|packed| ((packed >> 8).wrapping_mul(32)) as f32 / 524288.0)
            .unwrap_or(0.0);
        let coarse_shift = 4u32.min(terrain.mips.len().saturating_sub(1) as u32);
        let coarse_size = (terrain.size >> coarse_shift).max(1) as u32;
        // Intermediate maximum-height mip used for conservative per-sample
        // rejection inside the coarse-cell refinement loop. Shift 1 (2x2
        // level-0 cells per texel) gives the tightest useful bound; it is
        // only worthwhile when strictly finer than the coarse march level.
        let intermediate_shift = 1u32;
        let intermediate_enabled = terrain.size >= 4 && intermediate_shift < coarse_shift;
        let intermediate_size = if intermediate_enabled {
            (terrain.size >> intermediate_shift).max(1) as u32
        } else {
            0
        };
        let width = size + coarse_size + intermediate_size;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_terrain_cells"),
            size: wgpu::Extent3d {
                width,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let unpadded_row_bytes = width as usize * 4;
        let padded_row_bytes = (unpadded_row_bytes + 255) & !255;
        let mut bytes = vec![0u8; padded_row_bytes * size as usize];
        for z in 0..terrain.size {
            for x in 0..terrain.size {
                let source = z * terrain.size + x;
                let target = z * padded_row_bytes + x * 4;
                bytes[target..target + 4]
                    .copy_from_slice(&terrain.mips[0][source].raw().to_ne_bytes());
            }
            if z < coarse_size as usize {
                let coarse_level = &terrain.mips[coarse_shift as usize];
                for x in 0..coarse_size as usize {
                    let source = z * coarse_size as usize + x;
                    let target = z * padded_row_bytes + (size as usize + x) * 4;
                    bytes[target..target + 4]
                        .copy_from_slice(&coarse_level[source].raw().to_ne_bytes());
                }
            }
        }
        if intermediate_enabled {
            let padded = padded_intermediate_mip(&terrain.mips[0], terrain.size, intermediate_shift);
            for (texel_index, value) in padded.iter().enumerate() {
                let x = texel_index % intermediate_size as usize;
                let z = texel_index / intermediate_size as usize;
                let target =
                    z * padded_row_bytes + (size as usize + coarse_size as usize + x) * 4;
                bytes[target..target + 4].copy_from_slice(&value.to_ne_bytes());
            }
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row_bytes as u32),
                rows_per_image: Some(size),
            },
            wgpu::Extent3d {
                width,
                height: size,
                depth_or_array_layers: 1,
            },
        );
        self.terrain_detail_enabled = false;
        if let Some(detail) = terrain.detail_tables.as_ref() {
            if detail.level16.len() == 256 * 256
                && detail.level4.len() == 256 * 16
                && detail.level2.len() == 256 * 4
                && detail.final_zeroed.len() == 256
                && detail.blend_table.len() == 256 * 256
            {
                write_u32_texture(queue, &self.detail16_texture, 256, 256, &detail.level16);
                write_u32_texture(queue, &self.detail4_texture, 64, 64, &detail.level4);
                write_u32_texture(queue, &self.detail2_texture, 32, 32, &detail.level2);
                write_u32_texture(queue, &self.detail_zero_texture, 256, 1, &detail.final_zeroed);
                write_u8_texture(queue, &self.blend_texture, 0, 256, 256, &detail.blend_table);
                self.terrain_detail_enabled = true;
            }
        }
        let terrain_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let palette_view = self.palette_texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("comanche_gpu_world_bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&terrain_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&palette_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.object_atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.shade_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&self.detail16_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&self.detail4_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&self.detail2_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&self.detail_zero_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&self.blend_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&self.cloud_texture_view),
                },
            ],
        }));
        self.tads_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("comanche_gpu_tads_bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.tads_uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&terrain_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&palette_view),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&self.object_atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&self.shade_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&self.detail16_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(&self.detail4_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&self.detail2_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(&self.detail_zero_view),
                },
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(&self.blend_texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(&self.cloud_texture_view),
                },
            ],
        }));
        self.terrain_texture = Some(texture);
        self.terrain_token = terrain.cache_token();
        self.terrain_coarse_shift = coarse_shift;
        self.terrain_intermediate_shift = intermediate_enabled.then_some(intermediate_shift);
    }

    pub(crate) fn ensure_msaa(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self.sample_count == 1 {
            self.msaa_texture = None;
            return;
        }
        if self
            .msaa_texture
            .as_ref()
            .is_some_and(|(_, _, stored_width, stored_height)| {
                *stored_width == width && *stored_height == height
            })
        {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_world_msaa_color"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: self.sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.msaa_texture = Some((texture, view, width, height));
    }

    pub(crate) fn ensure_depth(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        if self
            .depth_texture
            .as_ref()
            .is_some_and(|(_, _, stored_width, stored_height)| {
                *stored_width == width && *stored_height == height
            })
        {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("comanche_gpu_world_depth"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: self.sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.depth_texture = Some((texture, view, width, height));
    }

    pub(crate) fn write_palette(&mut self, queue: &wgpu::Queue, palette: &[[u8; 3]; 256]) {
        if self.palette_cache.as_ref() == Some(palette) {
            return;
        }
        let mut bytes = [0u8; 1024];
        for (index, color) in palette.iter().enumerate() {
            let offset = index * 4;
            bytes[offset] = color[0];
            bytes[offset + 1] = color[1];
            bytes[offset + 2] = color[2];
            bytes[offset + 3] = 255;
        }
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.palette_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(1024),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 256,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        self.palette_cache = Some(*palette);
    }

    pub(crate) fn write_shade_table(&mut self, queue: &wgpu::Queue, scene: &GpuScene) {
        let table_source = scene
            .shade_table
            .as_ref()
            .filter(|table| table.len() >= 64 * 256)
            .cloned();
        let cache_hit = match (&self.shade_table_cache, &table_source) {
            (Some(Some(cached)), Some(current)) => {
                std::sync::Arc::ptr_eq(cached, current) || cached.as_slice() == current.as_slice()
            }
            (Some(None), None) => true,
            _ => false,
        };
        if cache_hit {
            return;
        }
        let identity_storage;
        let table = if let Some(table) = table_source.as_ref() {
            table.as_slice()
        } else {
            let mut identity = vec![0u8; 64 * 256];
            for row in 0..64usize {
                for column in 0..256usize {
                    identity[row * 256 + column] = column as u8;
                }
            }
            identity_storage = identity;
            identity_storage.as_slice()
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.shade_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &table[..64 * 256],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(64),
            },
            wgpu::Extent3d {
                width: 256,
                height: 64,
                depth_or_array_layers: 1,
            },
        );
        self.shade_table_cache = Some(table_source);
    }
}
