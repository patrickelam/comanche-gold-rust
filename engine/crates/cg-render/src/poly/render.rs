use crate::Frame;
use cg_asset::three_do::Model;
use super::clip::{clip_near_vertices, project_clipped_vertices};
use super::diagnostics::record_poly_stats;
use super::lighting::{evaluate_object_vertex_light, instance_lighting, InstanceLighting};
use super::raster::{emit_oracle_node, oracle_initial_area};
use super::rotate_entry_stack;
use super::{AttitudeEntry, Instance, OracleTriVertex, PolyCamera};

/// Render one model instance into the frame. `sin`/`cos` are the integer
/// full-circle trig already used by the voxel marcher (2.30 amplitude).
/// Depth keys come from the camera's per-frame `depth_scale` in the shared
/// oracle depth space, so occlusion against terrain is consistent.
pub fn render_instance(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
) {
    render_instance_animated(frame, inst, cam, sin, cos, &[0; 8]);
}

/// Render one instance with the oracle's face-animation register bytes.
/// A nonzero face animation-register byte advances the effective face
/// pointer by that many consecutive 0x1c-byte face records. Registers are
/// indexed exactly as authored; the runtime movement verb is responsible
/// for keeping the frame below the face's frame-count byte, so this
/// renderer performs no modulo of its own. Out-of-range corrupt input is
/// clamped only to avoid panicking in safe Rust.
pub fn render_instance_animated(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
    anim_regs: &[u8; 8],
) {
    render_instance_pose(frame, inst, cam, sin, cos, anim_regs, 0, 0);
}

/// Render one instance with full Euler attitude and face-animation
/// registers. The rotation planes are the oracle's roll(x/y), pitch(z/y),
/// yaw(x/z) chain. With zero pitch/roll the transform is bit-identical to
/// `render_instance`.
#[allow(clippy::too_many_arguments)]
pub fn render_instance_pose(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
    anim_regs: &[u8; 8],
    pitch: u32,
    roll: u32,
) {
    let entry = AttitudeEntry { pitch, roll, yaw: inst.yaw };
    render_instance_attitude(frame, inst, cam, sin, cos, anim_regs, &[entry]);
}

/// Distance-shaded variant of `render_instance_pose` - see
/// `render_instance_attitude_fogged` for the fog row semantics.
#[allow(clippy::too_many_arguments)]
pub fn render_instance_pose_fogged(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
    anim_regs: &[u8; 8],
    pitch: u32,
    roll: u32,
    fog: Option<(&[u8], u8)>,
) {
    let entry = AttitudeEntry { pitch, roll, yaw: inst.yaw };
    render_instance_attitude_fogged(frame, inst, cam, sin, cos, anim_regs, &[entry], fog);
}

/// Render one instance through the oracle's root-to-leaf transform-entry
/// stack. Each entry uses the roll/pitch/yaw plane order; the stack itself
/// applies leaf-to-root to vertices, exactly matching the oracle matrix
/// composition without collapsing distinct Euler triples by addition.
#[allow(clippy::too_many_arguments)]
pub fn render_instance_attitude(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
    anim_regs: &[u8; 8],
    attitude: &[AttitudeEntry],
) {
    render_instance_attitude_fogged(frame, inst, cam, sin, cos, anim_regs, attitude, None);
}

/// Distance-shaded variant of `render_instance_attitude`. `fog` carries the
/// primary 64-level shade table plus the selected fog row (0x20 identity -
/// 0x3f maximum haze); every emitted texel/flat color remaps through that
/// row, fading objects toward the haze exactly like the terrain marcher.
/// The oracle drives the same effect from its scaled-distance brightness
/// curve in the object cull pass; the row selection here is the caller's
/// distance computation.
#[allow(clippy::too_many_arguments)]
pub fn render_instance_attitude_fogged(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
    anim_regs: &[u8; 8],
    attitude: &[AttitudeEntry],
    fog: Option<(&[u8], u8)>,
) {
    render_instance_attitude_fogged_scaled(
        frame, inst, cam, sin, cos, anim_regs, attitude, fog, cg_mission::fixed_math::POSITION_UNITS_PER_FOOT,
    );
}

/// Scale-explicit form of [`render_instance_attitude_fogged`]. `scale` is the
/// object matrix scale in the oracle's 16.16 one-foot unit system; ordinary
/// world objects use `0x15555`, while effect/debris templates can carry a
/// randomized or template-specific replacement scale.
#[allow(clippy::too_many_arguments)]
pub fn render_instance_attitude_fogged_scaled(
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    sin: impl Fn(u32) -> i64,
    cos: impl Fn(u32) -> i64,
    anim_regs: &[u8; 8],
    attitude: &[AttitudeEntry],
    fog: Option<(&[u8], u8)>,
    scale: i64,
) {
    let cyaw = cos(cam.yaw);
    let syaw = sin(cam.yaw);
    let trig: Vec<[(bool, i64, i64); 3]> = attitude
        .iter()
        .map(|entry| {
            [
                (entry.roll != 0, cos(entry.roll), sin(entry.roll)),
                (entry.pitch != 0, cos(entry.pitch), sin(entry.pitch)),
                (entry.yaw != 0, cos(entry.yaw), sin(entry.yaw)),
            ]
        })
        .collect();

    // transform vertices: model space → world (yaw only) → camera space.
    // camera space: z forward, x right, y up-positive. Model coords are
    // small integers; the oracle shifts <<7 at load - reproduce that scale
    // here.

    // Camera-relative object origin in the oracle's signed-dword object
    // position space. The visual terrain repeats eight times inside that
    // space; collapsing deltas to one terrain period teleports objects
    // across repeat segments, so only the full 2^32 object wrap is valid
    // here.
    let origin_dx = crate::voxel::object_delta32(inst.x - cam.x);
    let origin_dz = crate::voxel::object_delta32(inst.z - cam.z);
    let origin_dy = inst.y - cam.y;
    let object_lighting = cam
        .object_lighting
        .as_ref()
        .map(|env| instance_lighting(env, inst.x, inst.y, inst.z, cam.x, cam.y, cam.z, attitude));

    record_poly_stats(|stats| {
        stats.instances += 1;
        stats.vertices_transformed += inst.model.vertices.len() as u64;
        stats.model_triangles += inst.model.triangles.len() as u64;
    });
    let mut screen: Vec<(i64, i64, i64)> = Vec::with_capacity(inst.model.vertices.len());
    for v in &inst.model.vertices {
        // Raw 3DO vertex units are 16.16 fixed-point FEET. The oracle's
        // object matrix diagonals are scale<<9 with vertices shifted <<7 at
        // load, so the net transform is v * scale >> 16. Ordinary world
        // objects carry the unit scale 0x15555 (one foot = 0x15555 world
        // units); effect/debris callers pass their object-scale lane.
        let mx = (v.x as i64 * scale) >> 16;
        let my = (v.y as i64 * scale) >> 16;
        let mz = (v.z as i64 * scale) >> 16;
        // 3DO model axes are x lateral, y longitudinal, z vertical. The
        // oracle rotation helper consumes them directly in `(x,z,y)` order:
        // positive longitudinal is aft (+z at yaw zero), so the nose is
        // negative z. No axis is mirrored here; in particular do not negate
        // raw y, which would reverse winding and break oracle backface
        // culling.
        let base_x = mx;
        let base_z = my;
        let base_y = mz;
        // Oracle plane order inside each entry: roll in x/y, pitch in z/y,
        // then yaw in x/z. Entries compose leaf-to-root.
        let (local_x, local_z, local_y) = rotate_entry_stack(base_x, base_z, base_y, &trig);
        let dx = local_x + origin_dx;
        let dz = local_z + origin_dz;
        let dy = local_y + origin_dy;
        // Byte-verified camera convention from the oracle object visibility
        // pass: forward depth is `-dz*cos(yaw) - dx*sin(yaw)`, so camera
        // forward is (-sin yaw, -cos yaw). Screen right remains
        // (cos yaw, -sin yaw), matching the horizontal ray-step signs.
        let cx = (dx * cyaw - dz * syaw) >> 30;
        let cz = -(dx * syaw + dz * cyaw) >> 30;
        let cy = dy;
        screen.push((cx, cy, cz));
    }

    // Oracle polygon walk: opaque triangles ((flags & 0x780) == 0) draw
    // immediately in model order - they are NOT depth-sorted. The
    // 0x100/0x200/0x400 special/blend classes queue into a deferred pass
    // shell-sorted far-to-near by signed depth key. The exact invisible
    // placeholder combination is class 0x100 with face byte +0x0f == 0x80.
    let mut deferred: Vec<usize> = Vec::new();
    for ti in 0..inst.model.triangles.len() {
        let face_index = animated_face_index(inst.model, inst.model.triangles[ti].face, anim_regs);
        let face = &inst.model.faces[face_index];
        let hi_color_and_deferred_class_mask = (1 << 7) | (1 << 8) | (1 << 9) | (1 << 10);
        if face.flags & hi_color_and_deferred_class_mask == 0 {
            draw_triangle(ti, frame, inst, cam, &screen, anim_regs, fog, object_lighting.as_ref());
        } else if face.flags & (1 << 8) == 0 || face.transparency_key != 128 {
            deferred.push(ti);
        }
    }
    record_poly_stats(|stats| stats.deferred_triangles += deferred.len() as u64);
    shell_sort_deferred(&mut deferred, |ti| deferred_sort_key(ti, inst, &screen));
    for &ti in &deferred {
        draw_triangle(ti, frame, inst, cam, &screen, anim_regs, fog, object_lighting.as_ref());
    }
}

/// Resolve the consecutive-record flipbook offset selected by the face's
/// animation register. Frame zero is the record referenced by the triangle.
pub(super) fn animated_face_index(model: &Model, base_face: usize, anim_regs: &[u8; 8]) -> usize {
    let face = &model.faces[base_face];
    let register = face.anim_register as usize;
    if register == 0 || face.anim_frames == 0 {
        return base_face;
    }
    let frame = anim_regs.get(register).copied().unwrap_or(0) as usize;
    (base_face + frame).min(model.faces.len() - 1)
}

/// Deferred in-object ordering key. The oracle queues the raw signed camera-z
/// sum `camz0+camz1+camz2`; it does not scale the value into raster depth
/// space and does not apply the face-flag 0x0800 minimum-z substitution that
/// scanline rasterization uses. Arithmetic is the oracle's wrapping dword
/// arithmetic.
pub(super) fn deferred_sort_key(ti: usize, inst: &Instance, screen: &[(i64, i64, i64)]) -> i32 {
    let t = &inst.model.triangles[ti];
    (screen[t.verts[0]].2 as i32)
        .wrapping_add(screen[t.verts[1]].2 as i32)
        .wrapping_add(screen[t.verts[2]].2 as i32)
}

/// Oracle diminishing-gap shell sort used for the deferred polygon queue:
/// gaps grow as `gap = gap*3+1` until reaching the count, divide by three on
/// each pass, and insertion-sort larger signed keys earlier. Equal-key order
/// is therefore the shell sort's data-dependent order, not stable model order.
pub(super) fn shell_sort_deferred(indices: &mut [usize], key: impl Fn(usize) -> i32) {
    let count = indices.len();
    if count < 2 {
        return;
    }
    let mut gap = 0usize;
    loop {
        gap = gap * 3 + 1;
        if gap >= count {
            break;
        }
    }
    loop {
        gap /= 3;
        for insert in gap..count {
            let value = indices[insert];
            let value_key = key(value);
            let mut hole = insert;
            while hole >= gap {
                let previous = hole - gap;
                let previous_value = indices[previous];
                if value_key <= key(previous_value) {
                    break;
                }
                indices[hole] = previous_value;
                hole = previous;
            }
            indices[hole] = value;
        }
        if gap < 2 {
            return;
        }
    }
}

/// Project, clip, cull and rasterize one model triangle with its constant
/// depth key.
pub(super) fn draw_triangle(
    ti: usize,
    frame: &mut Frame,
    inst: &Instance,
    cam: &PolyCamera,
    screen: &[(i64, i64, i64)],
    anim_regs: &[u8; 8],
    fog: Option<(&[u8], u8)>,
    lighting: Option<&InstanceLighting>,
) {
    record_poly_stats(|stats| stats.triangle_calls += 1);
    let t = &inst.model.triangles[ti];
    let face = &inst.model.faces[animated_face_index(inst.model, t.face, anim_regs)];
    let pts = [
        screen[t.verts[0]],
        screen[t.verts[1]],
        screen[t.verts[2]],
    ];
    let uv = t.verts.map(|vi| {
        (inst.model.vertices[vi].u as i64, inst.model.vertices[vi].v as i64)
    });
    let mut source_vertices = [
        OracleTriVertex { cam: pts[0], screen: (0, 0, 0), uv: uv[0], shade: 0 },
        OracleTriVertex { cam: pts[1], screen: (0, 0, 0), uv: uv[1], shade: 0 },
        OracleTriVertex { cam: pts[2], screen: (0, 0, 0), uv: uv[2], shade: 0 },
    ];

    // Clip once without lighting to establish the visibility/winding decision.
    // The oracle performs near clipping before its backface/area test.
    let mut geometric_clip = clip_near_vertices(&source_vertices);
    if geometric_clip.len < 3 {
        record_poly_stats(|stats| stats.near_culled += 1);
        return;
    }
    project_clipped_vertices(cam, &mut geometric_clip);
    let projected = geometric_clip.as_slice();

    // Backface cull unless double-sided - signed screen area of the first
    // projected fan triangle. Screen-space y-flip reverses winding: front
    // faces project to negative signed area in this projection.
    let area = (projected[1].screen.0 - projected[0].screen.0) as i128
        * (projected[2].screen.1 - projected[0].screen.1) as i128
        - (projected[2].screen.0 - projected[0].screen.0) as i128
            * (projected[1].screen.1 - projected[0].screen.1) as i128;
    if area >= 0 && face.flags & (1 << 6) == 0 {
        record_poly_stats(|stats| stats.backface_culled += 1);
        return;
    }

    // The oracle's cross-product sign is the opposite of the standard
    // screen-area expression above. Its winding polarity is all-ones for the
    // normal front orientation and zero for a double-sided backface; the
    // lighting evaluator XORs the dot product with that exact dword, so this
    // is a bitwise-not fold, not a boolean sign flip.
    let winding_polarity = if area <= 0 { !0u32 } else { 0 };
    let corner_shades = lighting.map(|lighting| {
        t.normals.map(|normal_index| {
            evaluate_object_vertex_light(
                inst.model.normals[normal_index],
                face,
                lighting,
                winding_polarity,
                lighting.use_mmx,
            )
        })
    });
    for (vertex, index) in source_vertices.iter_mut().zip(0usize..) {
        vertex.shade = corner_shades.map(|shades| shades[index]).unwrap_or(0);
    }

    // Clip again with the final corner-light values so intersection vertices
    // carry interpolated UV and shade attributes. Clipped and unclipped output
    // then share the oracle emitter ladder: winding exchange, initial area
    // quantization, recursive subdivision, mip/flat reduction, tiny-point
    // collapse, and scanline rasterization. This replaces the former direct
    // fan fill that bypassed all of those emitter behaviors after clipping.
    let mut clipped = clip_near_vertices(&source_vertices);
    project_clipped_vertices(cam, &mut clipped);
    let color = face.flat_color;
    let texture = face.texture_pixels.as_ref().filter(|pixels| {
        face.texture_width != 0 && face.texture_height != 0 && pixels.len() >= face.texture_width * face.texture_height
    });
    let texture_args = texture.map(|pixels| {
        (pixels.as_slice(), face.texture_width, face.texture_height, face.transparency_key)
    });

    let mut shared_clipped_area = None;
    for tri in 1..clipped.len - 1 {
        let mut oracle_vertices = [
            clipped.points[0],
            clipped.points[tri],
            clipped.points[tri + 1],
        ];
        // DAT_004242ac is a dword polarity, not a boolean. When it is nonzero
        // the emitter exchanges the second and third vertex-record pointers
        // before all subdivision, mip probes, point plots, and scan conversion.
        if winding_polarity != 0 {
            oracle_vertices.swap(1, 2);
        }
        // The oracle's one-behind-near case computes the backface/area state
        // once for the first replacement triangle and reuses that same dword
        // for the second clipped emission. Preserve that shared quality-state
        // behavior rather than independently reclassifying the second half of
        // the fan.
        if clipped.len > 3 && tri == 1 {
            shared_clipped_area = Some(oracle_initial_area(&oracle_vertices));
        }
        emit_oracle_node(
            frame,
            cam,
            &oracle_vertices,
            0,
            true,
            color,
            texture_args,
            face.flags,
            fog,
            if clipped.len > 3 { shared_clipped_area } else { None },
        );
    }
}
