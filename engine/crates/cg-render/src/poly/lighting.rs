use super::{AttitudeEntry, ObjectLighting};

#[derive(Clone, Copy, Debug)]
pub struct InstanceLighting {
    pub(super) diffuse_scale: u32,
    pub(super) ambient_base: u32,
    pub(super) diffuse_light: [i32; 3],
    pub(super) specular_light: [i32; 3],
    pub(super) use_mmx: bool,
}

/// Forward oracle rotation `004258d5`: roll, then pitch, then yaw, in the
/// oracle vector order `(x, longitudinal-z, vertical-y)`.
fn light_forward_rotate(vector: [i32; 3], roll: u32, yaw: u32, pitch: u32) -> [i32; 3] {
    cg_mission::forward_rotate_vector(
        vector,
        cg_mission::RotationTrig::interpolated(roll, pitch, yaw),
    )
}

/// Inverse/transpose oracle rotation `00425993`: inverse yaw, inverse pitch,
/// inverse roll. One call consumes one attitude entry.
fn light_inverse_rotate(vector: [i32; 3], roll: u32, yaw: u32, pitch: u32) -> [i32; 3] {
    cg_mission::inverse_rotate_vector(
        vector,
        cg_mission::RotationTrig::interpolated(roll, pitch, yaw),
    )
}

#[inline]
fn oracle_abs32(value: i32) -> u32 {
    value.wrapping_neg().unsigned_abs().max(value.unsigned_abs())
}

#[inline]
fn shrd_product8(first: i32, second: i32) -> i32 {
    let product = first as i64 * second as i64;
    (((product as u64) >> 8) as u32) as i32
}

/// Oracle approximate-vector normalizer in `00425200`. The length estimator
/// is `max + ((middle + smallest) * 5 >> 4) + 1`; multiplication by the
/// truncating reciprocal is extracted with the x86 SHRD bit-pair operation.
fn oracle_normalize_light_vector(vector: [i32; 3]) -> [i32; 3] {
    let abs_x = oracle_abs32(vector[0]);
    let mut abs_z = oracle_abs32(vector[1]);
    let mut abs_y = oracle_abs32(vector[2]);
    if abs_z <= abs_y {
        std::mem::swap(&mut abs_z, &mut abs_y);
    }
    let (maximum, middle, smallest) = if abs_x > abs_z {
        (abs_x, abs_z, abs_y)
    } else {
        (abs_z, abs_x.max(abs_y), abs_x.min(abs_y))
    };
    let length_estimate = maximum
        .wrapping_add(middle.wrapping_add(smallest).wrapping_mul(5) >> 4)
        .wrapping_add(1);
    if length_estimate == 0 || length_estimate > i32::MAX as u32 {
        return vector;
    }
    let reciprocal = i32::MAX / length_estimate as i32;
    [
        shrd_product8(vector[0], reciprocal),
        shrd_product8(vector[1], reciprocal),
        shrd_product8(vector[2], reciprocal),
    ]
}

/// Per-object terrain-shadow coefficient arithmetic from `00425200`.
pub(super) fn object_shadow_coefficients(
    object_x: i64,
    object_y: i64,
    object_z: i64,
    terrain_scale_bits: i32,
    occlusion_grid: Option<&[u8]>,
) -> (u32, u32) {
    let mut diffuse_scale = 200u32;
    let mut ambient_base = 48u32;
    if let Some(grid) = occlusion_grid.filter(|grid| grid.len() >= 256 * 256 * 4) {
        let x_term = ((object_x as u32).wrapping_add(1 << 20) >> 19) & (255 << 2);
        let z_term = ((object_z as u32).wrapping_add(1 << 20) >> 11) & (255 << 10);
        let shadow_byte = grid[z_term.wrapping_add(x_term) as usize + 1] as u32;
        let level_shift = (terrain_scale_bits as u32).wrapping_sub(3) & 31;
        let down_shift = (terrain_scale_bits as u32).wrapping_sub(5) & 31;
        let shadow_level = shadow_byte.wrapping_shl(level_shift);
        let object_y_u32 = object_y as u32;
        if shadow_level >= object_y_u32 {
            let occlusion = shadow_level
                .wrapping_sub(object_y_u32)
                .wrapping_shr(down_shift)
                .min(160);
            diffuse_scale = 200u32.wrapping_sub(occlusion);
            let ambient_drop = (occlusion >> 2).min(20);
            ambient_base = 48u32.wrapping_sub(ambient_drop);
        }
    }
    (diffuse_scale, ambient_base)
}

/// Evaluate the per-instance part of oracle object setup `00425200`: object
/// shadow coefficients, world sun vector, view/sun half-vector, and inverse
/// object-attitude transformation of both vectors. `attitude` is root-to-leaf,
/// the same ordering used for vertex transformation.
pub fn instance_lighting(
    env: &ObjectLighting,
    object_x: i64,
    object_y: i64,
    object_z: i64,
    camera_x: i64,
    camera_y: i64,
    camera_z: i64,
    attitude: &[AttitudeEntry],
) -> InstanceLighting {
    let (diffuse_scale, ambient_base) = object_shadow_coefficients(
        object_x,
        object_y,
        object_z,
        env.terrain_scale_bits,
        env.terrain_occlusion.as_deref(),
    );

    let mut diffuse_light = light_forward_rotate(
        [0, -(1 << 24), 0],
        0,
        env.sun_bearing,
        env.sun_pitch_angle,
    );

    // Camera-relative object origin in dword object-position space. The
    // oracle normalizes this view vector before adding it to the sun.
    let view = [
        crate::voxel::object_delta32(object_x - camera_x) as i32,
        crate::voxel::object_delta32(object_z - camera_z) as i32,
        (object_y - camera_y) as i32,
    ];
    let view_unit = oracle_normalize_light_vector(view);
    let half_vector = [
        view_unit[0].wrapping_add(diffuse_light[0]),
        view_unit[1].wrapping_add(diffuse_light[1]),
        view_unit[2].wrapping_add(diffuse_light[2]),
    ];
    // Bytes at 00425413..00425470 compute a second reciprocal normalization
    // but store the pre-normalization registers. The scale calculation is
    // architecturally dead; preserving that defect is required for oracle
    // specular magnitudes.
    let mut specular_light = half_vector;
    let _dead_scale_input = oracle_normalize_light_vector(half_vector);

    // Light vectors are world-frame directions. Inverse-rotate them through
    // the attitude entries root-to-leaf, matching the oracle's upward loop
    // over the same transform stack whose forward vertex composition is
    // leaf-to-root.
    for entry in attitude {
        diffuse_light = light_inverse_rotate(diffuse_light, entry.roll, entry.yaw, entry.pitch);
        specular_light = light_inverse_rotate(specular_light, entry.roll, entry.yaw, entry.pitch);
    }

    InstanceLighting { diffuse_scale, ambient_base, diffuse_light, specular_light, use_mmx: env.use_mmx }
}

#[inline]
fn saturate_i16(value: i32) -> i32 {
    value.clamp(i16::MIN as i32, i16::MAX as i32)
}

/// MMX `pmaddwd` dot-product path of `00428fb0`. Normal dwords saturate to
/// signed words; light components are arithmetic-shifted right by ten before
/// multiplication, and the 32-bit lane sum is arithmetic-shifted down by 22.
fn mmx_light_dot(normal: [i32; 3], light: [i32; 3]) -> i32 {
    let normal_x = saturate_i16(normal[0]);
    let normal_z = saturate_i16(normal[1]);
    let normal_y = saturate_i16(normal[2]);
    let light_x = light[0] >> 10;
    let light_z = light[1] >> 10;
    let light_y = light[2] >> 10;
    normal_x.wrapping_mul(light_x)
        .wrapping_add(normal_z.wrapping_mul(light_z))
        .wrapping_add(normal_y.wrapping_mul(light_y))
        >> 22
}

/// Scalar x86 high-half dot-product path of `00428fb0`.
fn scalar_light_dot(normal: [i32; 3], light: [i32; 3]) -> i32 {
    (((normal[0] as i64 * light[0] as i64) >> 32) as i32)
        .wrapping_add(((normal[1] as i64 * light[1] as i64) >> 32) as i32)
        .wrapping_add(((normal[2] as i64 * light[2] as i64) >> 32) as i32)
}

#[inline]
fn winding_folded_magnitude(dot: i32, polarity: u32) -> u32 {
    let folded = (dot as u32) ^ polarity;
    if (folded as i32) >= 0 {
        folded
    } else {
        folded.wrapping_neg() >> 3
    }
}

/// Vertex-lighting evaluator `00428fb0`, returning the transformed-vertex
/// `+0x28` shade coordinate. The high byte of that coordinate is the primary
/// shade-table row; low bits are interpolation precision.
pub(super) fn evaluate_object_vertex_light(
    normal: [i32; 3],
    face: &cg_asset::three_do::Face,
    lighting: &InstanceLighting,
    polarity: u32,
    use_mmx: bool,
) -> u32 {
    let (mut illumination, diffuse_cache_level) = if face.transparency_key != 0 {
        // A nonzero face +0x0f bypasses diffuse evaluation and doubles as
        // the fixed brightness base. This makes flipbook alpha faces
        // fullbright without consulting normals.
        ((face.transparency_key as u32) << 1, 0)
    } else {
        let dot = if use_mmx {
            mmx_light_dot(normal, lighting.diffuse_light)
        } else {
            scalar_light_dot(normal, lighting.diffuse_light)
        };
        let folded_magnitude = winding_folded_magnitude(dot, polarity);
        let scaled_diffuse = lighting.diffuse_scale.wrapping_mul(folded_magnitude);
        let primary_shade = lighting
            .ambient_base
            .wrapping_add(scaled_diffuse >> 8)
            .min(u8::MAX as u32);
        (primary_shade << 1, primary_shade)
    };

    if face.specular_enable != 0 {
        let dot = if use_mmx {
            mmx_light_dot(normal, lighting.specular_light)
        } else {
            scalar_light_dot(normal, lighting.specular_light)
        };
        let folded_magnitude = winding_folded_magnitude(dot, polarity);
        let specular_level = folded_magnitude.wrapping_add(1).min(u8::MAX as u32);
        let level_squared = specular_level.wrapping_mul(specular_level);
        let square_byte = (level_squared >> 8) & (u8::MAX as u32);
        let fourth_power_ish = level_squared.wrapping_mul(level_squared) >> 24;
        // Face +0x15 is the small specular-cache lane selector. Valid
        // specular surfaces use lanes 0..=3: diffuse, level, level²/256, and
        // the oracle's fourth-power-ish curve. Out-of-range lanes read
        // neighboring records in the oracle; clamp them to zero rather than
        // inventing cross-normal state.
        let selected_specular = match face.specular_cache_index {
            0 => diffuse_cache_level,
            1 => specular_level,
            2 => square_byte,
            3 => fourth_power_ish,
            _ => 0,
        };
        let specular_shift = face.specular_enable as u32 & 31;
        let specular_term = selected_specular.wrapping_shl(specular_shift) >> 8;
        illumination = illumination.wrapping_add(specular_term);
    }

    illumination.min(494) << 5
}

pub fn evaluate_face_corner_lighting_with_instance(
    lighting: &InstanceLighting,
    face: &cg_asset::three_do::Face,
    normals: [[i32; 3]; 3],
    winding_polarity: u32,
) -> [u32; 3] {
    normals.map(|normal| {
        evaluate_object_vertex_light(normal, face, lighting, winding_polarity, lighting.use_mmx)
    })
}

/// Evaluate the oracle per-corner lighting coordinates for one face outside
/// the scanline renderer. This exposes the same fixed-point object lighting
/// chain to presentation backends that rasterize through hardware instead of
/// the software polygon filler. `winding_polarity` is the oracle screen-space
/// winding dword: all ones for the normal front orientation and zero for a
/// double-sided backface.
pub fn evaluate_face_corner_lighting(
    env: &ObjectLighting,
    object_x: i64,
    object_y: i64,
    object_z: i64,
    camera_x: i64,
    camera_y: i64,
    camera_z: i64,
    attitude: &[AttitudeEntry],
    face: &cg_asset::three_do::Face,
    normals: [[i32; 3]; 3],
    winding_polarity: u32,
) -> [u32; 3] {
    let lighting = instance_lighting(
        env, object_x, object_y, object_z, camera_x, camera_y, camera_z, attitude,
    );
    evaluate_face_corner_lighting_with_instance(&lighting, face, normals, winding_polarity)
}
