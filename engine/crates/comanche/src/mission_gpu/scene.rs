use std::rc::Rc;

use cg_asset::three_do::{Face, Model, Triangle, Vertex};
use cg_mission::TransformEntry;

use crate::mission_objects::{
    animation_registers, articulated_player_visual_object, attitude_rotate_offset,
    coma_rotor_blur_selected, evaluate_part_pose, object_lod_depth_scale, object_view_plane_scale,
    visibility_plot_slot_scaled, visual_rotor_angle, ObjectRangeScale, ObjectRenderBinding,
    ObjectRenderPart,
};
use crate::mission_session::{MissionSession, MissionView};

use super::projection::{
    aperture_center_offset_ndc, camera_basis, nearest_palette_index, normalize, sun_light_vector,
};
use super::{GpuScene, GpuSceneObjectPart, OBJECT_SCALE, STOCK_GPU_DISTANCE_CELLS, WORLD_UNITS_PER_CELL};

fn unpowered_rotor_airborne(
    object: &cg_core::object::Object,
    terrain_height: i64,
    lower_extent: i64,
) -> bool {
    if object.behavior != cg_core::object::Behavior::Helicopter
        || object.dynamics.ground_contact_prev
    {
        return false;
    }
    let contact_plane = terrain_height.wrapping_sub(lower_extent);
    object.alt.wrapping_sub(contact_plane) > (WORLD_UNITS_PER_CELL * 0.5) as i64
}

#[allow(clippy::too_many_arguments)]
fn object_part_instances(
    binding: &ObjectRenderBinding,
    object: &cg_core::object::Object,
    structure_animation_frame: u8,
    camera_x: i64,
    camera_y: i64,
    camera_z: i64,
    camera_yaw: u32,
    tick: i64,
    wind_strength: u32,
    airborne_unpowered_rotor: bool,
    ground_articulation: Option<cg_core::sim::GroundAiState>,
    aircraft_articulation: Option<cg_core::sim::AircraftAiState>,
    player_lane_efams: bool,
    lod_depth_scale: u64,
    view_plane_scale: i32,
    range_scale: ObjectRangeScale,
    out: &mut Vec<GpuSceneObjectPart>,
) {
    let delta_x = cg_render::object_delta32(object.x - camera_x);
    let delta_z = cg_render::object_delta32(object.z - camera_z);
    let delta_alt = cg_render::object_delta32(object.alt - camera_y) as i32;
    let Some(visibility) = visibility_plot_slot_scaled(
        delta_x,
        delta_z,
        delta_alt,
        camera_yaw,
        binding.cull_radius,
        binding.lod_cutoffs,
        lod_depth_scale,
        view_plane_scale,
        range_scale,
    ) else {
        return;
    };
    let slot = visibility.slot;
    let dead = object.flags & cg_core::sim::OBJECT_DEAD_FLAG != 0 && !binding.dead_parts.is_empty();
    let live_parts: &[_] = if slot == 0 {
        &binding.parts
    } else {
        let lod_parts = &binding.lod_extra[slot - 1].1;
        if lod_parts.is_empty() {
            &binding.parts
        } else {
            lod_parts
        }
    };
    let parts: &[_] = if dead { &binding.dead_parts } else { live_parts };
    let plot_verb = if dead {
        binding.dead_plot_verb.as_str()
    } else if slot == 0 {
        binding.plot_verb.as_str()
    } else {
        binding.lod_extra[slot - 1].0.as_str()
    };
    let anim_regs = animation_registers(binding, structure_animation_frame);

    // High-detail COMA is a direct 23-part plot rather than the generic
    // rigid/attachment expansion. Mission WING objects use the same
    // byte-decoded plot as external ownship rendering; without this special
    // case both sharp and blur rotor meshes collapse onto the object origin
    // and neither rotor animates.
    if !dead && slot == 0 && plot_verb.eq_ignore_ascii_case("COMA") {
        let stores_rail = aircraft_articulation
            .map(|state| state.wing_aux_rail as u32)
            .unwrap_or(0);
        append_coma_ownship_parts(
            out,
            &GpuComaPartTable::Object(parts),
            object,
            stores_rail,
            player_lane_efams,
        );
        return;
    }

    append_assembly_parts(
        parts,
        plot_verb,
        object,
        binding.move_rate,
        anim_regs,
        camera_yaw,
        tick,
        wind_strength,
        airborne_unpowered_rotor,
        ground_articulation,
        out,
    );
}

/// Append one generic plot assembly's parts for an object - the shared
/// inner half of `object_part_instances` after visibility/LOD/dead-template
/// selection, also used directly by the non-COMA player ownship path.
#[allow(clippy::too_many_arguments)]
fn append_assembly_parts(
    parts: &[ObjectRenderPart],
    plot_verb: &str,
    object: &cg_core::object::Object,
    move_rate: Option<i32>,
    anim_regs: [u8; 8],
    camera_yaw: u32,
    tick: i64,
    wind_strength: u32,
    airborne_unpowered_rotor: bool,
    ground_articulation: Option<cg_core::sim::GroundAiState>,
    out: &mut Vec<GpuSceneObjectPart>,
) {
    let verb_is = |name: &str| plot_verb.eq_ignore_ascii_case(name);
    let articulated = [
        "TIRE", "TANK", "WTNK", "2SA6", "NANU", "SHAL", "HELO", "WOLF", "CHIN", "CHI2",
        "PROP", "SOCK", "PUMP",
    ]
    .iter()
    .any(|name| verb_is(name));

    let pump_rate = if verb_is("PUMP") {
        move_rate.unwrap_or(0).max(0) as u32
    } else {
        0
    };
    let pump_theta = pump_rate
        .wrapping_shl(19)
        .wrapping_mul(tick.max(0) as u32);
    let visual_unpowered_rotor = airborne_unpowered_rotor
        && object.dynamics.rotor_rail == 0
        && object.dynamics.rotor_angle == 0;
    let rotor_angle = if visual_unpowered_rotor {
        let phase = (object.x as u32)
            .wrapping_mul(0x9e37_79b9)
            .wrapping_add(object.z as u32);
        (tick.max(0) as u32)
            .wrapping_mul(63_930_368)
            .wrapping_add(phase)
    } else {
        visual_rotor_angle(object.dynamics.rotor_angle)
    };
    let gust_strength = wind_strength;
    let (steering, turret_yaw, gun_elevation) = ground_articulation
        .map(|ground| {
            (
                ground.steering_angle(),
                ground.actual_turret_yaw,
                ground.actual_turret_pitch as u32,
            )
        })
        .unwrap_or((0, 0, 0));
    let radar_rate = if verb_is("2SA6") || verb_is("NANU") || verb_is("SHAL") {
        move_rate.unwrap_or(0).max(0) as u32
    } else {
        0
    };
    let radar_spin = radar_rate
        .wrapping_shl(19)
        .wrapping_mul(tick.max(0) as u32);
    let state = cg_mission::ArticulationState {
        steering,
        turret_yaw,
        gun_elevation,
        rotor_angle,
        radar_spin,
        rotor_blur: visual_unpowered_rotor || (object.dynamics.lift_inst as u32) >= 512,
        wind_yaw: object.yaw,
        sock_joints: [
            object.rotor as u32,
            cg_mission::sock_joint23(gust_strength),
            cg_mission::sock_joint23(gust_strength),
        ],
        pump_theta,
    };
    let root_entry = TransformEntry {
        pitch: object.pitch,
        roll: object.roll,
        yaw: if verb_is("SOCK") { 0 } else { object.yaw },
    };
    let object_pos = (object.x, object.z, object.alt);
    let mut memo = vec![None; parts.len()];

    for (part_index, part) in parts.iter().enumerate() {
        // Match the oracle's exclusive sharp/blur rotor substitution. The
        // translucent blur mesh is the visible high-speed state; drawing the
        // sharp mesh underneath makes individual blades appear traceable and
        // defeats the substitution.
        if !cg_mission::assembly_role_visible(part.assembly.role, &state) {
            continue;
        }
        let mut pose_x = object.x;
        let mut pose_z = object.z;
        let mut pose_alt = object.alt;
        let mut pose_pitch = object.pitch;
        let mut pose_roll = object.roll;
        let mut pose_yaw = object.yaw;
        let mut entries = Vec::new();
        if articulated {
            if let Some(pose) = evaluate_part_pose(
                parts,
                part_index,
                root_entry,
                object_pos,
                &state,
                &mut memo,
            ) {
                pose_x = pose.x;
                pose_z = pose.z;
                pose_alt = pose.y;
                pose_pitch = pose.pitch;
                pose_yaw = pose.yaw;
                pose_roll = pose.roll;
                entries = pose.entries;
            }
        } else {
            let offset_x = (part.model_offset[0] as i64 * OBJECT_SCALE) >> 16;
            let offset_y = (part.model_offset[1] as i64 * OBJECT_SCALE) >> 16;
            let offset_z = (part.model_offset[2] as i64 * OBJECT_SCALE) >> 16;
            let (local_x, local_z, local_y) = attitude_rotate_offset(
                offset_x,
                offset_y,
                offset_z,
                object.pitch,
                object.roll,
                object.yaw,
            );
            pose_x += local_x;
            pose_z += local_z;
            pose_alt += local_y;
        }

        if entries.is_empty() {
            entries = vec![TransformEntry {
                pitch: pose_pitch,
                roll: pose_roll,
                yaw: if part.camera_facing {
                    camera_yaw
                } else {
                    pose_yaw
                },
            }];
        }
        out.push(GpuSceneObjectPart {
            model: part.model.clone(),
            x: pose_x,
            z: pose_z,
            y: pose_alt,
            entries,
            anim_regs,
            scale: OBJECT_SCALE,
            face_offset: 0,
            world_vertices: None,
            camera_vertices: None,
            alpha_override: None,
            post_cloud: false,
        });
    }
}

enum GpuComaPartTable<'a> {
    Player(&'a crate::mission_objects::PlayerModel),
    Object(&'a [ObjectRenderPart]),
}

impl GpuComaPartTable<'_> {
    fn model(&self, part_index: usize) -> Option<Rc<Model>> {
        match self {
            Self::Player(models) => match &models.kind {
                crate::mission_objects::PlayerModelKind::Coma(parts) => {
                    parts.get(part_index).cloned()
                }
                crate::mission_objects::PlayerModelKind::Assembly { .. } => None,
            },
            Self::Object(parts) => parts
                .iter()
                .find(|part| part.assembly.part_index == part_index)
                .map(|part| part.model.clone()),
        }
    }
}

/// Append the articulated COMA ownship plot for external views. This mirrors
/// the CPU plot's part ordering and actuator rails: gear doors/struts consume
/// the gear channel, bay doors/pylons consume the stores rail, the tail rotor
/// uses rotor angle as pitch, and the main rotor uses it as yaw.
fn append_coma_ownship_parts(
    out: &mut Vec<GpuSceneObjectPart>,
    models: &GpuComaPartTable<'_>,
    player: &cg_core::Object,
    stores_rail: u32,
    efams: bool,
) {
    let root = TransformEntry {
        pitch: player.pitch,
        roll: player.roll,
        yaw: player.yaw,
    };
    let zero = TransformEntry::default();
    let gear = player.dynamics.gear_channel;
    let stores = stores_rail as i32;
    let mut anim_regs = [0u8; 8];
    if stores != 0 {
        anim_regs[2] = 1;
    }
    if gear != 0 {
        anim_regs[3] = 1;
    }

    let push_part = {
        let object_pos = (player.x, player.z, player.alt);
        move |out: &mut Vec<GpuSceneObjectPart>,
              part_index: usize,
              attachment: Option<usize>,
              joint: TransformEntry,
              anim_regs: [u8; 8]| {
            let Some(model) = models.model(part_index) else {
                return;
            };
            let mut entries = vec![root];
            let mut part_position = object_pos;
            if let Some(attachment_index) = attachment {
                let attachment_offset = models
                    .model(0)
                    .and_then(|body| body.attachments.get(attachment_index).copied())
                    .unwrap_or([0; 3]);
                let (disp_x, disp_z, disp_alt) = cg_mission::attachment_displacement(
                    attachment_offset,
                    cg_mission::position_units_for_feet(1) as i32,
                    &entries,
                    1,
                );
                part_position = (
                    part_position.0.wrapping_add(disp_x as i64),
                    part_position.1.wrapping_add(disp_z as i64),
                    part_position.2.wrapping_add(disp_alt as i64),
                );
                entries.push(joint);
            }
            out.push(GpuSceneObjectPart {
                model: model.clone(),
                x: part_position.0,
                z: part_position.1,
                y: part_position.2,
                entries,
                anim_regs,
                scale: OBJECT_SCALE,
                face_offset: 0,
                world_vertices: None,
                camera_vertices: None,
                alpha_override: None,
                post_cloud: false,
            });
        }
    };

    push_part(out, 14, Some(13), zero, anim_regs);
    push_part(out, 14, Some(14), zero, anim_regs);
    if gear != 0 {
        push_part(out, 4, None, zero, anim_regs);
    }
    if stores != 0 {
        push_part(out, 19, None, zero, anim_regs);
    }

    if gear > 5 << 27 {
        let travel = gear.wrapping_sub(5 << 27) as u32;
        push_part(out, 10, Some(8), TransformEntry { pitch: travel, roll: travel, yaw: travel }, anim_regs);
        push_part(out, 11, Some(9), TransformEntry { pitch: travel, roll: travel.wrapping_neg(), yaw: travel.wrapping_neg() }, anim_regs);
        push_part(out, 12, Some(10), TransformEntry { pitch: travel, roll: 0, yaw: 0 }, anim_regs);
    }

    let mut gear_drive = gear as u32;
    if gear > 1 << 30 {
        gear_drive = (gear as u32)
            .wrapping_neg()
            .wrapping_mul(2)
            .wrapping_add(3 << 30);
    }
    let strut_pitch = gear_drive >> 3;
    push_part(out, 5, Some(3), TransformEntry { pitch: strut_pitch, roll: gear_drive, yaw: 0 }, anim_regs);
    let mirrored_roll = gear_drive.wrapping_neg();
    push_part(out, 6, Some(4), TransformEntry { pitch: strut_pitch, roll: mirrored_roll, yaw: 0 }, anim_regs);
    let center_pitch = (((mirrored_roll as i32) >> 4).wrapping_neg()) as u32;
    push_part(out, 20, Some(11), TransformEntry { pitch: center_pitch, roll: mirrored_roll, yaw: 0 }, anim_regs);
    push_part(out, 7, Some(5), TransformEntry { pitch: center_pitch, roll: gear_drive, yaw: 0 }, anim_regs);

    let stores_angle = stores as u32;
    let bay_angle = ((stores_angle as i32) >> 4) as u32;
    let right_bay = TransformEntry { pitch: bay_angle, roll: stores_angle, yaw: bay_angle.wrapping_neg() };
    push_part(out, 8, Some(6), right_bay, anim_regs);
    if stores != 0 {
        push_part(out, 15, Some(6), right_bay, anim_regs);
    }
    let left_bay = TransformEntry { pitch: bay_angle, roll: stores_angle.wrapping_neg(), yaw: bay_angle };
    push_part(out, 9, Some(7), left_bay, anim_regs);
    if stores != 0 {
        push_part(out, 16, Some(7), left_bay, anim_regs);
    }

    push_part(out, 0, None, zero, anim_regs);
    let gun_elevation = player.dynamics.gun_elevation as u32;
    let gun_azimuth = player.dynamics.gun_azimuth as u32;
    push_part(out, 13, Some(12), TransformEntry { pitch: gun_elevation, roll: 0, yaw: gun_azimuth }, anim_regs);
    push_part(out, 22, Some(12), TransformEntry { pitch: gun_elevation.wrapping_neg(), roll: 0, yaw: 0 }, anim_regs);
    push_part(out, 21, Some(17), TransformEntry { pitch: gun_elevation, roll: 0, yaw: 0 }, anim_regs);
    if efams {
        push_part(out, 18, None, zero, anim_regs);
    }

    let rotor_angle = visual_rotor_angle(player.dynamics.rotor_angle);
    push_part(out, 3, Some(2), TransformEntry { pitch: rotor_angle, roll: 0, yaw: 0 }, anim_regs);
    let main_joint = TransformEntry { pitch: 0, roll: 0, yaw: rotor_angle };
    let rotor_part = if coma_rotor_blur_selected(
        player.dynamics.lift_inst,
        player.dynamics.ground_contact_prev,
    ) {
        2
    } else {
        1
    };
    push_part(out, rotor_part, Some(1), main_joint, anim_regs);
}

fn gpu_file_to_world_scaled(raw_value: i32, scale: i64) -> i64 {
    (raw_value as i64 * scale) >> 16
}

/// Cylindrical effect-billboard placement from the oracle ordnance pass:
/// authored x is lateral, authored y is longitudinal depth, authored z is
/// vertical, and yaw is forced to the camera yaw.
fn gpu_cylindrical_billboard_vertices(
    model: &Model,
    origin_x: i64,
    origin_alt: i64,
    origin_z: i64,
    camera_yaw: u32,
    scale: i64,
) -> Vec<(i64, i64, i64)> {
    let cos_yaw = cg_render::voxel_cos(camera_yaw);
    let sin_yaw = cg_render::voxel_sin(camera_yaw);
    model
        .vertices
        .iter()
        .map(|vertex| {
            let lateral = gpu_file_to_world_scaled(vertex.x, scale);
            let longitudinal = -gpu_file_to_world_scaled(vertex.y, scale);
            let vertical = gpu_file_to_world_scaled(vertex.z, scale);
            let world_x =
                origin_x + ((lateral * cos_yaw) >> 30) - ((longitudinal * sin_yaw) >> 30);
            let world_z =
                origin_z - ((lateral * sin_yaw) >> 30) - ((longitudinal * cos_yaw) >> 30);
            (world_x, origin_alt + vertical, world_z)
        })
        .collect()
}

/// Velocity-tagged GLUE ribbon placement: authored-y low-bit vertices form
/// the tail at position - velocity; the other vertices form the head at the
/// object position.
fn gpu_glue_ribbon_vertices(
    model: &Model,
    origin_x: i64,
    origin_alt: i64,
    origin_z: i64,
    velocity_x: i64,
    velocity_alt: i64,
    velocity_z: i64,
) -> Vec<(i64, i64, i64)> {
    model
        .vertices
        .iter()
        .map(|vertex| {
            let (tail_x, tail_alt, tail_z) = if vertex.y & 1 != 0 {
                (
                    origin_x - velocity_x,
                    origin_alt - velocity_alt,
                    origin_z - velocity_z,
                )
            } else {
                (origin_x, origin_alt, origin_z)
            };
            (
                tail_x + gpu_file_to_world_scaled(vertex.x, OBJECT_SCALE),
                tail_alt + gpu_file_to_world_scaled(vertex.z, OBJECT_SCALE),
                tail_z,
            )
        })
        .collect()
}

/// Camera-facing tracer-dot card placement. The oracle uses one-pixel
/// NDOT/FDOT primitives beyond the close polygon-bolt cutoff. The mesh-only
/// GPU path represents those primitives as a small cylindrical card whose
/// world size is derived from depth, framebuffer width, and focal scale so
/// it remains a roughly constant two-pixel screen mark instead of shrinking
/// invisibly with distance.
fn gpu_tracer_dot_vertices(
    model: &Model,
    origin_x: i64,
    origin_alt: i64,
    origin_z: i64,
    camera_yaw: u32,
    forward_depth: i64,
    screen_radius_pixels: f32,
    focal_scale: f32,
    framebuffer_width: usize,
) -> Vec<(i64, i64, i64)> {
    let cos_yaw = cg_render::voxel_cos(camera_yaw) as f32 / (1u32 << 30) as f32;
    let sin_yaw = cg_render::voxel_sin(camera_yaw) as f32 / (1u32 << 30) as f32;
    let depth_cells = (forward_depth.max(1) as f32) / WORLD_UNITS_PER_CELL;
    let width = framebuffer_width.max(1) as f32;
    // Half-size in world units for approximately 1.25 pixels of screen
    // radius. The card's two visible coplanar triangles therefore cover a
    // roughly 2–3 pixel square at ordinary focal scales.
    let half_cells = screen_radius_pixels * depth_cells * 2.0 / (focal_scale.max(0.1) * width);
    let half_world = half_cells * WORLD_UNITS_PER_CELL;
    let count = model.vertices.len();
    (0..count)
        .map(|index| {
            let (sign_x, sign_y) = match index & 3 {
                0 => (1.0, -1.0),
                1 => (-1.0, -1.0),
                2 => (-1.0, 1.0),
                _ => (1.0, 1.0),
            };
            let lateral = sign_x * half_world;
            let vertical = sign_y * half_world;
            (
                origin_x + (lateral * cos_yaw) as i64,
                origin_alt + vertical as i64,
                origin_z - (lateral * sin_yaw) as i64,
            )
        })
        .collect()
}

fn push_gpu_part(
    scene: &mut GpuScene,
    model: &Rc<Model>,
    origin_x: i64,
    origin_alt: i64,
    origin_z: i64,
    pitch: u32,
    roll: u32,
    yaw: u32,
    scale: i64,
    face_offset: usize,
    world_vertices: Option<Vec<(i64, i64, i64)>>,
) {
    scene.objects.push(GpuSceneObjectPart {
        model: model.clone(),
        x: origin_x,
        z: origin_z,
        y: origin_alt,
        entries: vec![TransformEntry { pitch, roll, yaw }],
        anim_regs: [0; 8],
        scale,
        face_offset,
        world_vertices,
        camera_vertices: None,
        alpha_override: None,
        post_cloud: true,
    });
}

fn push_gpu_flipbook(
    scene: &mut GpuScene,
    model: &Rc<Model>,
    frame_index: i64,
    origin_x: i64,
    origin_alt: i64,
    origin_z: i64,
    scale: i64,
) {
    let frame = frame_index.max(0) as usize;
    let Some(face) = model.faces.get(frame) else {
        return;
    };
    if face.texture_pixels.is_none() || face.texture_width == 0 || face.texture_height == 0 {
        return;
    }
    let vertices = gpu_cylindrical_billboard_vertices(
        model,
        origin_x,
        origin_alt,
        origin_z,
        scene.yaw,
        scale,
    );
    push_gpu_part(
        scene,
        model,
        origin_x,
        origin_alt,
        origin_z,
        0,
        0,
        scene.yaw,
        scale,
        frame,
        Some(vertices),
    );
}

/// Convert oracle 8.8 screen-space billboard corners into the GPU object
/// pipeline's camera-space cell coordinates. The inverse projection includes
/// the viewport aperture-center shift applied by the object vertex shader, so
/// hardware rasterization lands on the same source-framebuffer pixels as the
/// CPU billboard pass rather than merely placing an approximate world sprite.
#[allow(clippy::too_many_arguments)]
fn screen_billboard_camera_vertices(
    corners8: &[(i64, i64)],
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
    zoom_focal_scale: f32,
    depth_cells: f32,
) -> Vec<[f32; 3]> {
    let width = viewport_width.max(1) as f32;
    let height = viewport_height.max(1) as f32;
    let focal_x = zoom_focal_scale.max(0.1);
    let focal_y = focal_x * width / height;
    let center_offset_ndc = aperture_center_offset_ndc(viewport_height, optical_viewport_height);
    corners8
        .iter()
        .map(|&(x8, y8)| {
            let frame_x = x8 as f32 / 256.0;
            let frame_y = y8 as f32 / 256.0;
            let local_x = frame_x - viewport_x as f32;
            let local_y = frame_y - viewport_y as f32;
            let ndc_x = local_x * 2.0 / width - 1.0;
            let ndc_y = 1.0 - local_y * 2.0 / height;
            [
                ndc_x * depth_cells / focal_x,
                (ndc_y - center_offset_ndc) * depth_cells / focal_y,
                depth_cells,
            ]
        })
        .collect()
}

/// Construct the same oracle celestial/projection camera used by the CPU
/// compositor. Positions are irrelevant to the screen-space billboard but the
/// yaw, focal coefficients, pitch displacement, roll shear, and aperture
/// pivot are all behaviorally significant.
pub(crate) fn gpu_celestial_poly_camera(
    session: &MissionSession,
    viewport_y: i32,
    optical_viewport_height: i32,
) -> cg_render::poly::PolyCamera {
    let frame_width = session.frame.width as i64;
    let frame_height = session.frame.height as i64;
    let view = session.view;
    let roll = view.roll as u32;
    let zoom_scalar = session.camera_system.zoom_scalar();
    let (kx, ky, shear_a, shear_b) = cg_render::poly::rolled_projection_coefficients_zoom(
        frame_width,
        frame_height,
        zoom_scalar,
        0,
        roll,
    );
    let pitch8 = cg_render::camera::presentation_object_pitch_displacement8(
        frame_width,
        frame_height,
        zoom_scalar,
        0,
        roll,
        view.pitch as u32,
    );
    cg_render::poly::PolyCamera {
        x: session.player_world.0,
        y: session.player_world.1,
        z: session.player_world.2,
        yaw: session.cam.angle,
        object_lighting: None,
        kx,
        ky,
        center_x8: frame_width * 128,
        center_y8: viewport_y as i64 * 256
            + optical_viewport_height as i64 * 128
            + pitch8 as i64,
        shear_pivot_y8: viewport_y as i64 * 256 + optical_viewport_height as i64 * 128,
        depth_scale: 0,
        pitch_roll_cos: 1 << 30,
        roll_shear_a: shear_a,
        roll_shear_b: shear_b,
    }
}

/// Append the mission sun/moon as the oracle's screen-space celestial
/// billboard. The generated card is placed just inside the GPU far plane;
/// terrain and opaque objects therefore occlude it through the same depth
/// target as the CPU compositor, while untouched sky at depth one still
/// leaves the disc visible. Exact far-plane coordinates can clip away on
/// hardware because the object shader maps them to `z == w`.
fn append_gpu_celestial_object(
    session: &MissionSession,
    scene: &mut GpuScene,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
) {
    let Some(model) = session.celestial_object.clone() else {
        return;
    };
    if model.vertices.len() < 4 {
        return;
    }
    let frame_width = session.frame.width as i64;
    let frame_height = session.frame.height as i64;
    let view = session.view;
    let roll = view.roll as u32;
    let celestial_cam = gpu_celestial_poly_camera(session, viewport_y, optical_viewport_height);
    let Some(billboard) = cg_render::project_celestial_billboard(
        &celestial_cam,
        roll,
        session.sun_bearing,
        session.sun_pitch_angle,
        frame_width,
        frame_height,
    ) else {
        return;
    };
    let vertices = screen_billboard_camera_vertices(
        &billboard.corners8,
        viewport_x,
        viewport_y,
        viewport_width,
        viewport_height,
        optical_viewport_height,
        scene.zoom_focal_scale,
        scene.max_distance_cells * 0.99999,
    );
    scene.objects.push(GpuSceneObjectPart {
        model,
        x: scene.camera_x,
        z: scene.camera_z,
        y: scene.camera_alt,
        entries: Vec::new(),
        anim_regs: [0; 8],
        scale: OBJECT_SCALE,
        face_offset: 0,
        world_vertices: None,
        camera_vertices: Some(vertices),
        alpha_override: None,
        post_cloud: false,
    });
}

/// Inverse-project one oracle framebuffer sample into a world-frame ray in
/// the GPU renderer's `(x, z, y)` coordinate order. This is used only for
/// flare visibility probes; the sprite placement itself remains the oracle
/// fixed-point screen-space result.
#[allow(clippy::too_many_arguments)]
fn screen_sample_world_direction(
    sample_x: i32,
    sample_y: i32,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
    zoom_focal_scale: f32,
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
) -> [f32; 3] {
    let width = viewport_width.max(1) as f32;
    let height = viewport_height.max(1) as f32;
    let focal_x = zoom_focal_scale.max(0.1);
    let focal_y = focal_x * width / height;
    let center_offset_ndc = aperture_center_offset_ndc(viewport_height, optical_viewport_height);
    let local_x = sample_x as f32 + 0.5 - viewport_x as f32;
    let local_y = sample_y as f32 + 0.5 - viewport_y as f32;
    let ndc_x = local_x * 2.0 / width - 1.0;
    let ndc_y = 1.0 - local_y * 2.0 / height;
    let camera_x = ndc_x / focal_x;
    let camera_y = (ndc_y - center_offset_ndc) / focal_y;
    normalize([
        right[0] * camera_x + up[0] * camera_y + forward[0],
        right[1] * camera_x + up[1] * camera_y + forward[1],
        right[2] * camera_x + up[2] * camera_y + forward[2],
    ])
}

/// Approximate the oracle depth-buffer visibility predicate with a heightfield
/// ray cast. The GPU depth target is not read back, and a shader cannot make
/// one sprite's uniform visibility depend on a distant depth texel. Terrain is
/// the dominant sun occluder; mission objects are intentionally not included
/// in this presentation-only approximation.
fn terrain_ray_visible(
    terrain: &cg_render::Terrain,
    camera_x: i64,
    camera_z: i64,
    camera_alt: i64,
    direction: [f32; 3],
    max_distance_cells: f32,
) -> bool {
    let max_distance = max_distance_cells.min(768.0).max(1.0);
    let vertical = direction[2];
    // Terrain elevation bytes cannot exceed this generously padded bound in
    // object-position units. Once an ascending ray is above it, no later
    // heightfield sample can occlude the sun.
    let max_terrain_height = ((320i64) << terrain.scale_bits()) >> 3;
    if vertical > 0.0 && camera_alt > max_terrain_height {
        return true;
    }
    let mut distance = 1.0f32;
    while distance < max_distance {
        let world_x = camera_x + (direction[0] * distance * WORLD_UNITS_PER_CELL) as i64;
        let world_z = camera_z + (direction[1] * distance * WORLD_UNITS_PER_CELL) as i64;
        let world_alt = camera_alt + (direction[2] * distance * WORLD_UNITS_PER_CELL) as i64;
        if vertical > 0.0 && world_alt > max_terrain_height {
            return true;
        }
        let terrain_height = i64::from(terrain.height_world(world_x as i32, world_z as i32));
        if world_alt <= terrain_height {
            return false;
        }
        distance += 1.0;
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn count_gpu_flare_visible(
    terrain: &cg_render::Terrain,
    scene: &GpuScene,
    samples: &[(i32, i32); 9],
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
) -> u8 {
    let (right, up, forward) = camera_basis(scene.yaw, scene.pitch, scene.roll);
    let right_edge = viewport_x.wrapping_add(viewport_width);
    let bottom_edge = viewport_y.wrapping_add(viewport_height);
    let mut count = 0u8;
    for &(sample_x, sample_y) in samples {
        if sample_x < viewport_x
            || sample_x > right_edge
            || sample_y < viewport_y
            || sample_y > bottom_edge
        {
            continue;
        }
        let direction = screen_sample_world_direction(
            sample_x,
            sample_y,
            viewport_x,
            viewport_y,
            viewport_width,
            viewport_height,
            optical_viewport_height,
            scene.zoom_focal_scale,
            right,
            up,
            forward,
        );
        if terrain_ray_visible(
            terrain,
            scene.camera_x,
            scene.camera_z,
            scene.camera_alt,
            direction,
            scene.max_distance_cells,
        ) {
            count += 1;
        }
    }
    count
}

/// Append the oracle six-ghost lens-flare chain after all world/ordnance
/// objects. Each generated card is inverse-projected at one cell of camera
/// depth, so the translucent pass draws it over the scene just as the oracle's
/// near-depth flare cards do. The number of visible terrain samples selects
/// the same FLARE.3DO flipbook frames as the CPU depth-buffer implementation.
#[allow(clippy::too_many_arguments)]
fn append_gpu_sun_lens_flare(
    session: &MissionSession,
    scene: &mut GpuScene,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
) {
    let flare_camera_gate = crate::camera::MODE_TABLE[session.camera_system.mode() as usize].aux4 != 0;
    if !session.celestial_is_sun || !flare_camera_gate {
        return;
    }
    let Some(model) = session.ordnance_assets.flare.clone() else {
        return;
    };
    if model.vertices.len() < 4 {
        return;
    }
    let frame_width = session.frame.width as i64;
    let frame_height = session.frame.height as i64;
    let roll = session.view.roll as u32;
    let celestial_cam = gpu_celestial_poly_camera(session, viewport_y, optical_viewport_height);
    let Some(projected) = cg_render::project_sun_flare_billboard(
        &celestial_cam,
        roll,
        session.sun_bearing,
        session.sun_pitch_angle,
        frame_width,
        frame_height,
    ) else {
        return;
    };
    let center_x8 = projected.center_x8 as i32;
    let center_y8 = projected.center_y8 as i32;
    let samples = cg_render::sun_flare_visibility_samples(
        center_x8,
        center_y8,
        projected.x_cos,
        projected.x_sin,
    );
    let visible_count = count_gpu_flare_visible(
        &session.terrain,
        scene,
        &samples,
        viewport_x,
        viewport_y,
        viewport_width,
        viewport_height,
        optical_viewport_height,
    );
    let base_frame = 9u8.wrapping_sub(visible_count);
    if base_frame > 7 {
        return;
    }
    let screen_center_x8 = celestial_cam.center_x8 as i32;
    let screen_center_y8 = celestial_cam.shear_pivot_y8 as i32;
    let ghosts = cg_render::sun_flare_ghost_chain(
        center_x8,
        center_y8,
        screen_center_x8,
        screen_center_y8,
        projected.scale_seed,
        base_frame,
    );
    for ghost in &ghosts {
        let (corners8, _, _) = cg_render::sky::sun_flare_quad_corners(
            ghost.center_x8,
            ghost.center_y8,
            ghost.scale_seed,
            roll,
            frame_width,
            frame_height,
        );
        let vertices = screen_billboard_camera_vertices(
            &corners8,
            viewport_x,
            viewport_y,
            viewport_width,
            viewport_height,
            optical_viewport_height,
            scene.zoom_focal_scale,
            1.0,
        );
        let mut anim_regs = [0u8; 8];
        anim_regs[1] = ghost.frame_index;
        scene.objects.push(GpuSceneObjectPart {
            model: model.clone(),
            x: scene.camera_x,
            z: scene.camera_z,
            y: scene.camera_alt,
            entries: Vec::new(),
            anim_regs,
            scale: OBJECT_SCALE,
            face_offset: 0,
            world_vertices: None,
            camera_vertices: Some(vertices),
            alpha_override: None,
            post_cloud: true,
        });
    }
    let last = ghosts[5];
    scene.sun_glare_level = cg_render::sun_flare_glare_level(
        last.center_x8,
        last.center_y8,
        screen_center_x8,
        screen_center_y8,
        base_frame,
        frame_width as u32,
    );
}

#[derive(Default)]
struct GpuWeatherQuads {
    solid: Vec<[f32; 3]>,
    single_blend: Vec<[f32; 3]>,
    double_blend: Vec<[f32; 3]>,
}

/// Project one precipitation particle through the same continuous pinhole
/// camera used by GPU objects. The returned depth is camera-space forward
/// cells; the screen coordinates are source-framebuffer pixels.
#[allow(clippy::too_many_arguments)]
fn gpu_weather_screen_position(
    scene: &GpuScene,
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
    world_x: i32,
    world_z: i32,
    world_alt: i32,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
) -> Option<(f32, f32, f32)> {
    let world = [
        cg_render::object_delta32(i64::from(world_x) - scene.camera_x) as f32 / WORLD_UNITS_PER_CELL,
        cg_render::object_delta32(i64::from(world_z) - scene.camera_z) as f32 / WORLD_UNITS_PER_CELL,
        (i64::from(world_alt) - scene.camera_alt) as f32 / WORLD_UNITS_PER_CELL,
    ];
    let camera_x = world[0] * right[0] + world[1] * right[1] + world[2] * right[2];
    let camera_y = world[0] * up[0] + world[1] * up[1] + world[2] * up[2];
    let depth = world[0] * forward[0] + world[1] * forward[1] + world[2] * forward[2];
    let oracle_near_cells = cg_render::WEATHER_NEAR_DEPTH as f32 / WORLD_UNITS_PER_CELL;
    if depth < oracle_near_cells {
        return None;
    }
    let width = viewport_width.max(1) as f32;
    let height = viewport_height.max(1) as f32;
    let focal_x = scene.zoom_focal_scale.max(0.1);
    let focal_y = focal_x * width / height;
    let center_offset_ndc = aperture_center_offset_ndc(viewport_height, optical_viewport_height);
    let ndc_x = camera_x * focal_x / depth;
    let ndc_y = camera_y * focal_y / depth + center_offset_ndc;
    Some((
        viewport_x as f32 + (ndc_x + 1.0) * width * 0.5,
        viewport_y as f32 + (1.0 - ndc_y) * height * 0.5,
        depth,
    ))
}

/// Inverse-project one logical oracle precipitation pixel into a camera-
/// parallel card. At high internal resolutions the logical pixel is scaled
/// up so rain and snow remain visible instead of collapsing to subpixel
/// specks; at oracle-class resolutions the scale is one framebuffer pixel.
#[allow(clippy::too_many_arguments)]
fn append_gpu_weather_pixel(
    positions: &mut Vec<[f32; 3]>,
    center_x: f32,
    center_y: f32,
    offset_x: i32,
    offset_y: i32,
    scale: f32,
    depth_cells: f32,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
    zoom_focal_scale: f32,
) {
    let x0 = center_x + (offset_x as f32 - 0.5) * scale;
    let x1 = center_x + (offset_x as f32 + 0.5) * scale;
    let y0 = center_y + (offset_y as f32 - 0.5) * scale;
    let y1 = center_y + (offset_y as f32 + 0.5) * scale;
    let corners8 = [
        ((x0 * 256.0) as i64, (y0 * 256.0) as i64),
        ((x1 * 256.0) as i64, (y0 * 256.0) as i64),
        ((x1 * 256.0) as i64, (y1 * 256.0) as i64),
        ((x0 * 256.0) as i64, (y1 * 256.0) as i64),
    ];
    positions.extend(screen_billboard_camera_vertices(
        &corners8,
        viewport_x,
        viewport_y,
        viewport_width,
        viewport_height,
        optical_viewport_height,
        zoom_focal_scale,
        depth_cells,
    ));
}

fn gpu_weather_model(
    name: &str,
    vertex_count: usize,
    color: u8,
    palette: &[[u8; 3]; 256],
) -> Rc<Model> {
    let quad_count = vertex_count / 4;
    let mut triangles = Vec::with_capacity(quad_count * 2);
    for quad in 0..quad_count {
        let base = quad * 4;
        triangles.push(Triangle {
            flags: 0,
            face: 0,
            verts: [base, base + 1, base + 2],
            normals: [0; 3],
        });
        triangles.push(Triangle {
            flags: 0,
            face: 0,
            verts: [base, base + 2, base + 3],
            normals: [0; 3],
        });
    }
    Rc::new(Model {
        name: name.to_string(),
        header_dwords: [0; 7],
        faces: vec![Face {
            texture: String::new(),
            tex_wlog2: 0,
            tex_hlog2: 0,
            transparency_key: 0,
            rgb: palette[color as usize],
            specular_enable: 0,
            specular_cache_index: 0,
            // Double-sided plus a transparency class keeps every precipitation
            // card in the non-depth-writing translucent object pass. The part's
            // alpha override supplies the oracle blend-tier approximation.
            flags: (1 << 6) | (1 << 9),
            flat_color: color,
            texture_pixels: None,
            texture_width: 0,
            texture_height: 0,
            anim_frames: 0,
            anim_register: 0,
        }],
        vertices: (0..vertex_count)
            .map(|_| Vertex { x: 0, y: 0, z: 0, u: 0, v: 0 })
            .collect(),
        triangles,
        normals: Vec::new(),
        attachments: Vec::new(),
    })
}

fn push_gpu_weather_batch(
    scene: &mut GpuScene,
    name: &str,
    positions: Vec<[f32; 3]>,
    color: u8,
    palette: &[[u8; 3]; 256],
    alpha: f32,
) {
    if positions.is_empty() {
        return;
    }
    let model = gpu_weather_model(name, positions.len(), color, palette);
    scene.objects.push(GpuSceneObjectPart {
        model,
        x: scene.camera_x,
        z: scene.camera_z,
        y: scene.camera_alt,
        entries: Vec::new(),
        anim_regs: [0; 8],
        scale: OBJECT_SCALE,
        face_offset: 0,
        world_vertices: None,
        camera_vertices: Some(positions),
        alpha_override: Some(alpha),
        post_cloud: true,
    });
}

/// Append oracle precipitation as depth-tested screen-space cards. Particle
/// motion, respawn state, tier distances, colors, and counts remain owned by
/// the canonical CPU weather system; this is only the GPU rasterization of
/// that state. Scene insertion orders these after ordnance and before the
/// near-depth lens-flare cards, matching the oracle compositor's purpose if
/// not its indexed blend-table arithmetic.
#[allow(clippy::too_many_arguments)]
fn append_gpu_weather(
    session: &MissionSession,
    scene: &mut GpuScene,
    viewport_x: i32,
    viewport_y: i32,
    viewport_width: i32,
    viewport_height: i32,
    optical_viewport_height: i32,
) {
    let mode = session.weather.mode();
    let Some(color) = session.weather.active_color() else {
        return;
    };
    let particles: Vec<_> = session.weather.particle_positions().enumerate().collect();
    if particles.is_empty() {
        return;
    }
    let weather_cam = gpu_celestial_poly_camera(session, viewport_y, optical_viewport_height);
    let (right, up, forward) = camera_basis(scene.yaw, scene.pitch, scene.roll);
    let scale = (session.frame.width as f32 / 640.0).max(1.0);
    let clip_margin = scale * 4.0;
    let mut quads = GpuWeatherQuads::default();
    for (index, (world_x, world_z, world_alt)) in particles {
        let Some(forward_depth) = session.weather.particle_forward_depth(index, &weather_cam) else {
            continue;
        };
        let Some((center_x, center_y, depth_cells)) = gpu_weather_screen_position(
            scene,
            right,
            up,
            forward,
            world_x,
            world_z,
            world_alt,
            viewport_x,
            viewport_y,
            viewport_width,
            viewport_height,
            optical_viewport_height,
        ) else {
            continue;
        };
        if center_x < viewport_x as f32 - clip_margin
            || center_x > (viewport_x + viewport_width) as f32 + clip_margin
            || center_y < viewport_y as f32 - clip_margin
            || center_y > (viewport_y + viewport_height) as f32 + clip_margin
        {
            continue;
        }
        let append = |offset_x, offset_y, target: &mut Vec<[f32; 3]>| {
            append_gpu_weather_pixel(
                target,
                center_x,
                center_y,
                offset_x,
                offset_y,
                scale,
                depth_cells,
                viewport_x,
                viewport_y,
                viewport_width,
                viewport_height,
                optical_viewport_height,
                scene.zoom_focal_scale,
            );
        };
        if mode == 1 {
            match cg_render::snow_tier(forward_depth) {
                cg_render::SnowTier::NearCross => {
                    append(0, 0, &mut quads.solid);
                    for (offset_x, offset_y) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                        append(offset_x, offset_y, &mut quads.single_blend);
                    }
                }
                cg_render::SnowTier::Solid => append(0, 0, &mut quads.solid),
                cg_render::SnowTier::SingleBlend => append(0, 0, &mut quads.single_blend),
                cg_render::SnowTier::DoubleBlend => append(0, 0, &mut quads.double_blend),
            }
        } else if mode == 2 {
            match cg_render::rain_tier(forward_depth) {
                cg_render::RainTier::NearStreak => {
                    append(0, 1, &mut quads.solid);
                    for offset_y in [0, -1, -2] {
                        append(0, offset_y, &mut quads.single_blend);
                    }
                }
                cg_render::RainTier::MiddleThree => {
                    for offset_y in [1, 0, -1] {
                        append(0, offset_y, &mut quads.single_blend);
                    }
                }
                cg_render::RainTier::FarTwo => {
                    for offset_y in [0, 1] {
                        append(0, offset_y, &mut quads.single_blend);
                    }
                }
            }
        }
    }
    push_gpu_weather_batch(
        scene,
        "gpu-weather-solid",
        quads.solid,
        color,
        &session.palette,
        1.0,
    );
    push_gpu_weather_batch(
        scene,
        "gpu-weather-single-blend",
        quads.single_blend,
        color,
        &session.palette,
        0.5,
    );
    push_gpu_weather_batch(
        scene,
        "gpu-weather-double-blend",
        quads.double_blend,
        color,
        &session.palette,
        0.25,
    );
}

/// Append the ordnance/effect object-table entries that are real world
/// geometry in the oracle compositor: projectile bodies, cannon bolts,
/// debris, explosion flipbooks, persistent fire/smoke, smoke-trail
/// ribbons, tracer-dot cards, and depth-compensated motor flares.
fn collect_gpu_ordnance_objects(
    session: &MissionSession,
    view: &MissionView,
    scene: &mut GpuScene,
) {
    for entry in &view.objects {
        let object_index = entry.index;
        let object = &entry.object;
        if !object.alive
            || !(object.behavior.is_ordnance()
                || object.behavior == cg_core::object::Behavior::Effect
                || object.behavior == cg_core::object::Behavior::Debris)
        {
            continue;
        }
        if session.view.hidden_ordnance == Some(object_index) {
            continue;
        }
        let world_x = object.x;
        let world_alt = object.alt;
        let world_z = object.z;
        match object.behavior {
            cg_core::object::Behavior::Projectile
            | cg_core::object::Behavior::Hellfire
            | cg_core::object::Behavior::Stinger => {
                let delta_x = cg_render::object_delta32(world_x - scene.camera_x);
                let delta_z = cg_render::object_delta32(world_z - scene.camera_z);
                let sin_yaw = cg_render::voxel_sin(scene.yaw);
                let cos_yaw = cg_render::voxel_cos(scene.yaw);
                let forward_depth = (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30;
                let feet = forward_depth / OBJECT_SCALE;
                let ordnance_scale = (session.frame.width / 384).max(1) as i64;
                let model = if feet < 30 * ordnance_scale {
                    session
                        .ordnance_assets
                        .rocket_h
                        .as_ref()
                        .or(session.ordnance_assets.rocket_l.as_ref())
                } else {
                    session
                        .ordnance_assets
                        .rocket_l
                        .as_ref()
                        .or(session.ordnance_assets.rocket_h.as_ref())
                };
                if let Some(model) = model {
                    push_gpu_part(
                        scene,
                        model,
                        world_x,
                        world_alt,
                        world_z,
                        object.pitch,
                        object.roll,
                        object.yaw,
                        OBJECT_SCALE,
                        0,
                        None,
                    );
                }
                if let Some(flare) = session.ordnance_assets.flare.as_ref() {
                    // FLARE is a screen-space primitive in the CPU oracle
                    // pass, not a world-size cylindrical card. Preserve its
                    // visibility with a depth-compensated camera-facing quad
                    // while reusing the real LF flipbook texture frames.
                    let frame = (object.age.max(0) / 2) % 8;
                    if flare
                        .faces
                        .get(frame as usize)
                        .and_then(|face| face.texture_pixels.as_ref())
                        .is_some()
                    {
                        let vertices = gpu_tracer_dot_vertices(
                            flare,
                            world_x,
                            world_alt,
                            world_z,
                            scene.yaw,
                            forward_depth,
                            3.5,
                            scene.zoom_focal_scale,
                            session.frame.width,
                        );
                        push_gpu_part(
                            scene,
                            flare,
                            world_x,
                            world_alt,
                            world_z,
                            0,
                            0,
                            scene.yaw,
                            OBJECT_SCALE,
                            frame as usize,
                            Some(vertices),
                        );
                    }
                }
            }
            cg_core::object::Behavior::Bullet => {
                if let Some(model) = session.ordnance_assets.bullet.as_ref() {
                    let delta_x = cg_render::object_delta32(world_x - scene.camera_x);
                    let delta_z = cg_render::object_delta32(world_z - scene.camera_z);
                    let sin_yaw = cg_render::voxel_sin(scene.yaw);
                    let cos_yaw = cg_render::voxel_cos(scene.yaw);
                    let forward_depth = (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30;
                    let feet = forward_depth / OBJECT_SCALE;
                    if feet < 80 {
                        push_gpu_part(
                            scene,
                            model,
                            world_x,
                            world_alt,
                            world_z,
                            object.pitch,
                            object.roll,
                            object.yaw,
                            OBJECT_SCALE,
                            0,
                            None,
                        );
                    } else {
                        let vertices = gpu_tracer_dot_vertices(
                            model,
                            world_x,
                            world_alt,
                            world_z,
                            scene.yaw,
                            forward_depth,
                            1.25,
                            scene.zoom_focal_scale,
                            session.frame.width,
                        );
                        push_gpu_part(
                            scene,
                            model,
                            world_x,
                            world_alt,
                            world_z,
                            0,
                            0,
                            scene.yaw,
                            OBJECT_SCALE,
                            0,
                            Some(vertices),
                        );
                    }
                }
            }
            cg_core::object::Behavior::Debris => {
                let model = if object.damage & 1 == 0 {
                    session
                        .ordnance_assets
                        .deb01
                        .as_ref()
                        .or(session.ordnance_assets.emb01.as_ref())
                } else {
                    session
                        .ordnance_assets
                        .emb01
                        .as_ref()
                        .or(session.ordnance_assets.deb01.as_ref())
                };
                if let Some(model) = model {
                    let packed = (object.damage >> 1).max(0);
                    let scale = if packed == 0 { OBJECT_SCALE } else { packed };
                    push_gpu_part(
                        scene,
                        model,
                        world_x,
                        world_alt,
                        world_z,
                        object.pitch,
                        object.roll,
                        object.yaw,
                        scale,
                        0,
                        None,
                    );
                }
            }
            cg_core::object::Behavior::Effect => {
                if entry.effect_role == cg_core::sim::EFFECT_ROLE_FIRE {
                    if let Some(model) = session.ordnance_assets.flames.as_ref() {
                        push_gpu_flipbook(
                            scene,
                            model,
                            i64::from(entry.effect_frame),
                            world_x,
                            world_alt,
                            world_z,
                            object.blast_radius,
                        );
                    }
                    continue;
                }
                if entry.effect_role == cg_core::sim::EFFECT_ROLE_SMOKE_EMITTER {
                    continue;
                }
                if entry.effect_role == cg_core::sim::EFFECT_ROLE_SMOKE_CHILD {
                    if let Some(model) = session.ordnance_assets.smoke.as_ref() {
                        push_gpu_flipbook(
                            scene,
                            model,
                            i64::from(entry.effect_frame),
                            world_x,
                            world_alt,
                            world_z,
                            object.blast_radius,
                        );
                    }
                    continue;
                }
                let Some(kind) = cg_core::weapons::EffectKind::from_object_flags(object.flags) else {
                    continue;
                };
                let frame_index = kind.frame_at(object.age);
                match kind {
                    cg_core::weapons::EffectKind::SmokeTrail => {
                        if let Some(model) = session.ordnance_assets.trail.as_ref() {
                            let frame = frame_index.max(0) as usize;
                            if model
                                .faces
                                .get(frame)
                                .and_then(|face| face.texture_pixels.as_ref())
                                .is_some()
                            {
                                let vertices = gpu_glue_ribbon_vertices(
                                    model,
                                    world_x,
                                    world_alt,
                                    world_z,
                                    object.vx,
                                    object.vy,
                                    object.vz,
                                );
                                push_gpu_part(
                                    scene,
                                    model,
                                    world_x,
                                    world_alt,
                                    world_z,
                                    0,
                                    0,
                                    0,
                                    OBJECT_SCALE,
                                    frame,
                                    Some(vertices),
                                );
                            }
                        }
                    }
                    cg_core::weapons::EffectKind::Smoke => {
                        if let Some(model) = session.ordnance_assets.smoke.as_ref() {
                            push_gpu_flipbook(
                                scene,
                                model,
                                frame_index,
                                world_x,
                                world_alt,
                                world_z,
                                OBJECT_SCALE,
                            );
                        }
                    }
                    cg_core::weapons::EffectKind::DirtBoom
                    | cg_core::weapons::EffectKind::DustBoom
                    | cg_core::weapons::EffectKind::AirBoom
                    | cg_core::weapons::EffectKind::WetBoom
                    | cg_core::weapons::EffectKind::NukeBoom
                    | cg_core::weapons::EffectKind::DirtHit => {
                        let model = match kind {
                            cg_core::weapons::EffectKind::DirtBoom => {
                                session.ordnance_assets.dirtboom.as_ref()
                            }
                            cg_core::weapons::EffectKind::DustBoom => session
                                .ordnance_assets
                                .dust
                                .as_ref()
                                .or(session.ordnance_assets.dirtboom.as_ref()),
                            cg_core::weapons::EffectKind::AirBoom => {
                                session.ordnance_assets.airboom.as_ref()
                            }
                            cg_core::weapons::EffectKind::WetBoom => {
                                session.ordnance_assets.wetu.as_ref()
                            }
                            cg_core::weapons::EffectKind::NukeBoom => {
                                session.ordnance_assets.nuke2.as_ref()
                            }
                            cg_core::weapons::EffectKind::DirtHit => {
                                session.ordnance_assets.sparks.as_ref()
                            }
                            _ => None,
                        };
                        if let Some(model) = model {
                            push_gpu_flipbook(
                                scene,
                                model,
                                frame_index,
                                world_x,
                                world_alt,
                                world_z,
                                OBJECT_SCALE,
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_scene_objects(
    session: &MissionSession,
    view: &MissionView,
    scene: &mut GpuScene,
    zoom_scalar: u32,
    viewport_width: i64,
) {
    let lod_scale = object_lod_depth_scale(
        zoom_scalar,
        session.frame.width as i64,
        viewport_width,
    );
    let view_plane_scale = object_view_plane_scale(zoom_scalar, scene.roll);
    let range_scale = ObjectRangeScale::for_level(session.object_distance_level);
    let mut ordered = Vec::new();
    let cos_yaw = cg_render::voxel_cos(scene.yaw);
    let sin_yaw = cg_render::voxel_sin(scene.yaw);
    for (binding_index, binding) in session.object_models.iter().enumerate() {
        let Some(entry) = view.object_by_generation(binding.id) else {
            continue;
        };
        if !entry.object.alive
            || !view.binding_matches_type(binding.id.index, binding.type_index, binding.dead_type_index)
        {
            continue;
        }
        let object = &entry.object;
        // Oracle `DAT_00449af4`: the camera-tracked object is dropped from
        // the object plot whenever the camera rides inside it (team-mate
        // cockpit especially - the wingman fuselage cone).
        if session.view.hidden_tracked == Some(binding.id.index) {
            continue;
        }
        let delta_x = cg_render::object_delta32(object.x - scene.camera_x);
        let delta_z = cg_render::object_delta32(object.z - scene.camera_z);
        let forward_depth = (-(delta_x * sin_yaw + delta_z * cos_yaw)) >> 30;
        ordered.push((forward_depth, binding_index));
    }
    ordered.sort_by_key(|&(depth, _)| std::cmp::Reverse(depth));
    for (_, binding_index) in ordered {
        let Some(binding) = session.object_models.get(binding_index) else {
            continue;
        };
        let Some(entry) = view.object_by_generation(binding.id) else {
            continue;
        };
        let object = &entry.object;
        let ground = session
            .terrain
            .direct_height_world(object.x as i32, object.z as i32) as i64;
        let lower_extent = entry.collision.lower_extent;
        let airborne_unpowered_rotor = unpowered_rotor_airborne(object, ground, lower_extent);
        object_part_instances(
            binding,
            object,
            entry.structure_animation_frame,
            scene.camera_x,
            scene.camera_alt,
            scene.camera_z,
            scene.yaw,
            view.tick,
            view.wind.strength,
            airborne_unpowered_rotor,
            view.ground_ai(binding.id),
            view.aircraft_ai(binding.id),
            view.player_lane_efams(binding.id),
            lod_scale,
            view_plane_scale,
            range_scale,
            &mut scene.objects,
        );
    }

    if let (Some(models), Some(player)) = (
        session.player_model.as_ref(),
        articulated_player_visual_object(view, session.view.external),
    ) {
        match &models.kind {
            crate::mission_objects::PlayerModelKind::Coma(_) => {
                append_coma_ownship_parts(
                    &mut scene.objects,
                    &GpuComaPartTable::Player(models),
                    player,
                    view.stores_rail,
                    view.efams,
                );
            }
            crate::mission_objects::PlayerModelKind::Assembly { parts, plot_verb } => {
                // Generic-assembly ownship: the same HELO articulation the
                // NPC path evaluates, driven by the player object's own
                // dynamics. The parked-aircraft unpowered-rotor visual does
                // not apply to the live ownship. Player-driven ground
                // vehicles articulate from the same servoed turret/steering
                // lanes the CPU ownship path and the NPC object pass
                // consume - the TANK/WTNK plot verbs read them identically.
                append_assembly_parts(
                    parts,
                    plot_verb,
                    player,
                    None,
                    [0u8; 8],
                    scene.yaw,
                    view.tick,
                    view.wind.strength,
                    false,
                    view.player.and_then(|id| view.ground_ai(id)),
                    &mut scene.objects,
                );
            }
        }
    }
    collect_gpu_ordnance_objects(session, view, scene);
}

impl MissionSession {
    pub(crate) fn extract_gpu_scene(&mut self) -> GpuScene {
        if let Some(world_view) = self.mp_mission_view.as_ref() {
            crate::mission_objects::sync_dynamic_object_render_bindings_view(
                world_view,
                &mut self.object_models,
                &self.dead_object_templates,
            );
        } else {
            self.sync_dynamic_object_render_bindings();
        }
        let terrain_scale = ObjectRangeScale::for_level(self.terrain_distance_level);
        let max_distance_cells = STOCK_GPU_DISTANCE_CELLS
            * terrain_scale.num as f32
            / terrain_scale.den as f32;
        let view = self.view;
        let fog_color_index = self
            .sky
            .as_ref()
            .map(|sky| sky.haze_index)
            .filter(|&index| index != 0)
            .unwrap_or_else(|| nearest_palette_index([112, 142, 158], &self.palette));
        let sky_color_index = self
            .sky
            .as_ref()
            .and_then(|sky| sky.levels.get(16).or_else(|| sky.levels.last()))
            .copied()
            .unwrap_or_else(|| nearest_palette_index([78, 116, 174], &self.palette));
        let mip_quality = self.effective_mip_quality();
        let detail_mip0 = cg_render::voxel::mip0_crossing_cells(mip_quality, view.roll as u32);
        let detail_cutoff = detail_mip0;
        let world_viewport = self.world_viewport_rect();
        let optical_viewport_height = self.optical_aperture_height(world_viewport.h);
        let mut scene = GpuScene {
            camera_x: view.x,
            camera_z: view.z,
            camera_alt: view.alt,
            yaw: view.yaw,
            pitch: view.pitch as u32,
            roll: view.roll as u32,
            zoom_focal_scale: self.camera_system.zoom_focal_scale_q16() as f32 / 65536.0,
            max_distance_cells,
            terrain_detail_mip0_cells: detail_mip0 as f32,
            terrain_detail_cutoff_cells: detail_cutoff as f32,
            fog_color_index,
            sky_color_index,
            sun_light: sun_light_vector(self.sun_pitch_angle, self.sun_bearing),
            shade_table: self.shade_table.clone(),
            blend_table: Some(self.blend_table.clone()),
            object_lighting: Some(cg_render::poly::ObjectLighting {
                sun_pitch_angle: self.sun_pitch_angle,
                sun_bearing: self.sun_bearing,
                terrain_scale_bits: self.terrain.scale_bits() as i32,
                terrain_occlusion: Some(self.terrain_occlusion.clone()),
                use_mmx: true,
            }),
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        let object_viewport_width = self.world_viewport_rect().w as i64;
        // Typed presentation boundary: everything the collect pass needs
        // from the simulation comes through this snapshot; non-sim host
        // resources (terrain probe, ordnance models, render bindings)
        // remain session-owned. Multiplayer must consume its network
        // replica here as well: the startup Sim is static setup state in that
        // mode, so ordnance and moving remote players exist only in the
        // session's `mp_mission_view` snapshot.
        let fallback_view;
        let mission_view = if let Some(world_view) = self.mp_mission_view.as_ref() {
            world_view
        } else {
            fallback_view = MissionView::from_sim(&self.sim);
            &fallback_view
        };
        // Celestial cards come first in insertion order. If the asset uses a
        // translucent/filter face family, later translucent world geometry
        // still blends over it because those passes do not write depth.
        append_gpu_celestial_object(
            self,
            &mut scene,
            world_viewport.x,
            world_viewport.y,
            world_viewport.w,
            world_viewport.h,
            optical_viewport_height,
        );
        collect_scene_objects(
            self,
            mission_view,
            &mut scene,
            self.camera_system.zoom_scalar(),
            object_viewport_width,
        );
        append_gpu_weather(
            self,
            &mut scene,
            world_viewport.x,
            world_viewport.y,
            world_viewport.w,
            world_viewport.h,
            optical_viewport_height,
        );
        append_gpu_sun_lens_flare(
            self,
            &mut scene,
            world_viewport.x,
            world_viewport.y,
            world_viewport.w,
            world_viewport.h,
            optical_viewport_height,
        );
        scene
    }

    /// Extract the target-lock TADS inset using the same target-camera
    /// geometry as the byte-decoded CPU inset, but expressed as the
    /// presentation-only GPU scene contract.
    pub(crate) fn extract_gpu_tads_scene(
        &mut self,
        target_id: cg_core::object::ObjectId,
    ) -> Option<GpuScene> {
        if let Some(world_view) = self.mp_mission_view.as_ref() {
            crate::mission_objects::sync_dynamic_object_render_bindings_view(
                world_view,
                &mut self.object_models,
                &self.dead_object_templates,
            );
        } else {
            self.sync_dynamic_object_render_bindings();
        }
        let fallback_view;
        let mission_view = if let Some(world_view) = self.mp_mission_view.as_ref() {
            world_view
        } else {
            fallback_view = MissionView::from_sim(&self.sim);
            &fallback_view
        };
        let player = &mission_view.player_object()?.object;
        let target = &mission_view.object_by_generation(target_id)?.object;
        let radius = self.target_radius_world(target_id);
        let target_vertical_offset = self.target_vertical_center(target_id);
        let tads = crate::mfd::tads_camera(
            target.x,
            target.z,
            target.alt,
            target_vertical_offset,
            radius,
            player.x,
            player.z,
            player.alt,
        );
        const TADS_ZOOM_SCALAR: u32 = cg_mission::oracle_angle_degrees(40);
        let terrain_scale = ObjectRangeScale::for_level(self.terrain_distance_level);
        let max_distance_cells = STOCK_GPU_DISTANCE_CELLS
            * terrain_scale.num as f32
            / terrain_scale.den as f32;
        let fog_color_index = self
            .sky
            .as_ref()
            .map(|sky| sky.haze_index)
            .filter(|&index| index != 0)
            .unwrap_or_else(|| nearest_palette_index([112, 142, 158], &self.palette));
        let sky_color_index = self
            .sky
            .as_ref()
            .and_then(|sky| sky.levels.get(16).or_else(|| sky.levels.last()))
            .copied()
            .unwrap_or_else(|| nearest_palette_index([78, 116, 174], &self.palette));
        let inset_width = self
            .gpu_tads_viewport
            .map(|(_, _, width, _)| width as i64)
            .unwrap_or(96);
        let base_mip_quality = self.effective_mip_quality();
        let mip_quality = if 2 * inset_width <= self.frame.width as i64 {
            (base_mip_quality >> 3) * 3
        } else {
            base_mip_quality
        };
        let detail_mip0 = cg_render::voxel::mip0_crossing_cells(mip_quality, 0);
        let detail_cutoff = detail_mip0;
        let mut scene = GpuScene {
            camera_x: tads.x,
            camera_z: tads.z,
            camera_alt: tads.alt,
            yaw: tads.yaw,
            pitch: tads.pitch as u32,
            roll: 0,
            zoom_focal_scale: cg_render::camera::zoom_focal_scale_q16(TADS_ZOOM_SCALAR) as f32
                / 65536.0,
            max_distance_cells,
            terrain_detail_mip0_cells: detail_mip0 as f32,
            terrain_detail_cutoff_cells: detail_cutoff as f32,
            fog_color_index,
            sky_color_index,
            sun_light: sun_light_vector(self.sun_pitch_angle, self.sun_bearing),
            shade_table: self.shade_table.clone(),
            blend_table: Some(self.blend_table.clone()),
            object_lighting: Some(cg_render::poly::ObjectLighting {
                sun_pitch_angle: self.sun_pitch_angle,
                sun_bearing: self.sun_bearing,
                terrain_scale_bits: self.terrain.scale_bits() as i32,
                terrain_occlusion: Some(self.terrain_occlusion.clone()),
                use_mmx: true,
            }),
            sun_glare_level: 0,
            objects: Vec::new(),
        };
        collect_scene_objects(self, mission_view, &mut scene, TADS_ZOOM_SCALAR, inset_width);
        Some(scene)
    }
}

#[cfg(test)]
mod tests {
    use cg_shell::FrameSource;

    use super::*;

    const FOOT: i64 = cg_mission::POSITION_UNITS_PER_FOOT;

    fn helicopter_at_alt(alt: i64) -> cg_core::object::Object {
        cg_core::object::Object {
            generation: 0,
            alive: true,
            behavior: cg_core::object::Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt,
            flags: 0,
            damage: 0,
            hull: 1,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
        }
    }

    fn empty_model() -> Rc<Model> {
        Rc::new(Model {
            name: String::new(),
            header_dwords: [0; 7],
            faces: Vec::new(),
            vertices: Vec::new(),
            triangles: Vec::new(),
            normals: Vec::new(),
            attachments: Vec::new(),
        })
    }

    fn rigid_binding(move_control: Option<i32>) -> ObjectRenderBinding {
        ObjectRenderBinding {
            id: cg_core::ObjectId { index: 0, generation: 1 },
            type_index: 0,
            dead_type_index: None,
            display_name: String::new(),
            object_class: 0,
            plot_verb: String::new(),
            dead_plot_verb: String::new(),
            move_verb: String::new(),
            move_rate: None,
            move_control,
            parts: vec![ObjectRenderPart {
                model: empty_model(),
                model_offset: [0; 3],
                camera_facing: false,
                assembly: cg_mission::AssemblyPart {
                    part_index: 0,
                    role: cg_mission::AssemblyRole::Rigid,
                    attach_parent: None,
                    attachment: 0,
                },
            }],
            dead_parts: Vec::new(),
            cull_radius: WORLD_UNITS_PER_CELL as i64,
            vertical_center: 0,
            upper_extent: 0,
            lod_cutoffs: [None, None],
            lod_extra: Vec::new(),
            live_template: None,
        }
    }

    #[test]
    fn screen_billboard_inverse_projection_reproduces_oracle_pixels_with_aperture_offset() {
        let corners8 = [
            ((20.5 * 256.0) as i64, (10.5 * 256.0) as i64),
            ((41.5 * 256.0) as i64, (10.5 * 256.0) as i64),
            ((41.5 * 256.0) as i64, (31.5 * 256.0) as i64),
            ((20.5 * 256.0) as i64, (31.5 * 256.0) as i64),
        ];
        let depth = 7.25f32;
        let zoom = 1.37f32;
        let vertices = screen_billboard_camera_vertices(
            &corners8,
            0,
            0,
            64,
            64,
            48,
            zoom,
            depth,
        );
        let focal_x = zoom;
        let focal_y = zoom;
        let center_offset = aperture_center_offset_ndc(64, 48);
        for (vertex, &(x8, y8)) in vertices.iter().zip(corners8.iter()) {
            let ndc_x = vertex[0] * focal_x / vertex[2];
            let ndc_y = vertex[1] * focal_y / vertex[2] + center_offset;
            let screen_x = (ndc_x + 1.0) * 32.0;
            let screen_y = (1.0 - ndc_y) * 32.0;
            assert!(
                (screen_x - x8 as f32 / 256.0).abs() < 0.001
                    && (screen_y - y8 as f32 / 256.0).abs() < 0.001,
                "inverse projection must round-trip the oracle screen coordinate: vertex {vertex:?}, expected ({},{}), got ({screen_x},{screen_y})",
                x8 as f32 / 256.0,
                y8 as f32 / 256.0,
            );
        }
        let straight_ahead = screen_billboard_camera_vertices(&[(32 * 256, 24 * 256)], 0, 0, 64, 64, 48, zoom, depth);
        assert!(
            straight_ahead[0][0].abs() < 0.001 && straight_ahead[0][1].abs() < 0.001,
            "the unextended aperture center must inverse-project to the camera straight-ahead axis: {:?}",
            straight_ahead[0],
        );
    }

    #[test]
    fn terrain_ray_visibility_tracks_heightfield_occlusion() {
        let size = 16usize;
        let elevations = vec![8u8; size * size];
        let colors = vec![0u8; size * size];
        let characters = vec![0u8; size * size];
        let terrain = cg_render::Terrain::from_oracle_maps(size, &elevations, &colors, &characters, 19);
        let cell = WORLD_UNITS_PER_CELL as i64;
        let ground = i64::from(terrain.height_world(0, 0));
        let camera_alt = ground + cell / 4;
        assert!(
            terrain_ray_visible(&terrain, 0, 0, camera_alt, [0.0, 0.0, 0.5], 50.0),
            "an ascending ray above the heightfield remains visible"
        );
        assert!(
            !terrain_ray_visible(&terrain, 0, 0, camera_alt, [0.0, 0.0, -0.5], 50.0),
            "a descending ray intersects the heightfield"
        );
    }

    #[test]
    fn gpu_object_parts_carry_structure_animation_registers() {
        let binding = rigid_binding(Some(5));
        let mut object = helicopter_at_alt(0);
        object.behavior = cg_core::object::Behavior::Structure;
        object.z = (-5.0 * WORLD_UNITS_PER_CELL) as i64;
        let mut parts = Vec::new();

        object_part_instances(
            &binding,
            &object,
            7,
            0,
            0,
            0,
            0,
            0,
            0,
            false,
            None,
            None,
            false,
            0x800,
            0xfc0c,
            ObjectRangeScale::STOCK,
            &mut parts,
        );

        assert_eq!(
            parts.len(),
            1,
            "the test object remains inside the visibility window"
        );
        assert_eq!(parts[0].anim_regs[5], 7);
    }

    fn asset_vfs() -> Option<cg_asset::Vfs> {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Cgold.pff");
        if !archive.exists() {
            eprintln!("skipping: {} not present", archive.display());
            return None;
        }
        Some(crate::asset_stack::build_vfs(archive.to_str().unwrap()))
    }

    fn prepare_visible_snow_session(session: &mut MissionSession) {
        session.weather.set_mode(1);
        session.camera_system.select_mode(crate::camera::MODE_FULL_SCREEN);
        session.view.alt = 32 * WORLD_UNITS_PER_CELL as i64;
        session.player_world.1 = session.view.alt;
        let viewport = session.world_viewport_rect();
        let optical_height = session.optical_aperture_height(viewport.h);
        let cam = gpu_celestial_poly_camera(session, viewport.y, optical_height);
        let mut rng = cg_render::WeatherVisualRng::new();
        session.weather.advance_visibility(&cam, &mut rng);
    }

    #[test]
    fn gpu_scene_extracts_weather_as_tiered_camera_space_cards() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        prepare_visible_snow_session(&mut session);

        let scene = session.extract_gpu_scene();
        let weather_parts: Vec<_> = scene
            .objects
            .iter()
            .filter(|part| part.model.name.starts_with("gpu-weather-"))
            .collect();
        assert!(
            !weather_parts.is_empty(),
            "active oracle precipitation must produce GPU weather batches"
        );
        assert!(
            weather_parts.iter().all(|part| {
                part.post_cloud
                    && part.camera_vertices.as_ref().is_some_and(|vertices| {
                        vertices.len() % 4 == 0
                            && vertices.iter().all(|vertex| vertex[2] > 0.0 && vertex[2] < 8.0)
                    })
            }),
            "weather batches are post-cloud camera-space quads at near precipitation depths"
        );
        let alphas: std::collections::BTreeSet<_> = weather_parts
            .iter()
            .filter_map(|part| part.alpha_override.map(|alpha| alpha.to_bits()))
            .collect();
        assert!(
            alphas.len() >= 2,
            "distance tiers must preserve distinct oracle blend coverage groups: {alphas:?}"
        );
    }

    #[test]
    fn gpu_render_draws_extracted_weather_cards() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        prepare_visible_snow_session(&mut session);

        let with_weather = session.extract_gpu_scene();
        if !with_weather
            .objects
            .iter()
            .any(|part| part.model.name.starts_with("gpu-weather-"))
        {
            return;
        }
        let mut without_weather = with_weather.clone();
        without_weather
            .objects
            .retain(|part| !part.model.name.starts_with("gpu-weather-"));
        let render = |scene: &GpuScene| {
            match crate::mission_gpu::render_scene_offscreen(
                session.frame.width as u32,
                session.frame.height as u32,
                &session.terrain,
                scene,
                session.clouds.as_ref(),
                &session.palette,
            ) {
                Ok(pixels) => Some(pixels),
                Err(error) if error.contains("no wgpu adapter") => None,
                Err(error) => panic!("GPU weather validation render failed: {error}"),
            }
        };
        let Some(with_pixels) = render(&with_weather) else { return };
        let Some(without_pixels) = render(&without_weather) else { return };
        let changed = with_pixels
            .chunks_exact(4)
            .zip(without_pixels.chunks_exact(4))
            .filter(|(with, without)| with != without)
            .count();
        assert!(
            changed >= 32,
            "extracted precipitation must visibly alter the GPU frame; changed={changed}"
        );
    }

    #[test]
    fn gpu_scene_extracts_actual_c1m1_sun_when_camera_faces_it() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        assert!(session.celestial_object.is_some(), "C1M1 must bind a celestial object");
        assert!(session.ordnance_assets.flare.is_some(), "C1M1 assets must bind FLARE.3DO");
        session.cam.angle = 0x4000_0000;
        session.view.yaw = 0x4000_0000;
        session.camera_system.select_mode(crate::camera::MODE_FULL_SCREEN);
        session.view.alt = 32 * WORLD_UNITS_PER_CELL as i64;

        let scene = session.extract_gpu_scene();
        let viewport = session.world_viewport_rect();
        let optical_height = session.optical_aperture_height(viewport.h);
        let celestial_cam = gpu_celestial_poly_camera(&session, viewport.y, optical_height);
        assert!(
            cg_render::project_sun_flare_billboard(
                &celestial_cam,
                session.view.roll as u32,
                session.sun_bearing,
                session.sun_pitch_angle,
                session.frame.width as i64,
                session.frame.height as i64,
            )
            .is_some(),
            "the real C1M1 sun must project in front of the camera for this regression pose"
        );
        let camera_cards = scene
            .objects
            .iter()
            .filter(|part| part.camera_vertices.is_some())
            .count();
        assert_eq!(
            camera_cards,
            7,
            "facing the actual C1M1 sun in full-screen mode should extract the disc plus six ghosts; glare={}",
            scene.sun_glare_level
        );

        session.camera_system.select_mode(crate::camera::MODE_FORWARD_COCKPIT);
        let cockpit_scene = session.extract_gpu_scene();
        let cockpit_cards = cockpit_scene
            .objects
            .iter()
            .filter(|part| part.camera_vertices.is_some())
            .count();
        assert_eq!(
            cockpit_cards,
            1,
            "forward cockpit keeps the celestial disc but oracle camera metadata gates the flare chain"
        );
    }

    #[test]
    fn gpu_scene_extracts_celestial_disc_and_six_flare_ghosts_as_camera_space_cards() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        if session.celestial_object.is_none() || session.ordnance_assets.flare.is_none() {
            return;
        }
        session.sun_bearing = session.cam.angle.wrapping_add(0x8000_0000);
        session.sun_pitch_angle = 0xf000_0000;
        session.celestial_is_sun = true;
        session.camera_system.select_mode(crate::camera::MODE_FULL_SCREEN);
        session.view.alt = 32 * WORLD_UNITS_PER_CELL as i64;

        let scene = session.extract_gpu_scene();
        let camera_cards: Vec<_> = scene
            .objects
            .iter()
            .filter(|part| part.camera_vertices.is_some())
            .collect();
        assert_eq!(
            camera_cards.len(),
            7,
            "one celestial billboard plus six oracle lens-flare ghosts should be extracted"
        );
        assert!(
            !camera_cards[0].post_cloud
                && camera_cards[0]
                    .camera_vertices
                    .as_ref()
                    .is_some_and(|vertices| vertices.len() == 4
                        && vertices.iter().all(|vertex| {
                            vertex[2] < scene.max_distance_cells
                                && vertex[2] > scene.max_distance_cells * 0.9999
                        })),
            "the celestial card uses the pre-cloud far-depth sky layer just inside the hardware clip boundary"
        );
        assert!(
            camera_cards[1..].iter().all(|part| {
                part.post_cloud
                    && part.camera_vertices
                        .as_ref()
                        .is_some_and(|vertices| vertices.len() == 4 && vertices.iter().all(|vertex| vertex[2] == 1.0))
            }),
            "the six flare ghosts use the oracle post-cloud near-depth overlay layer"
        );
    }

    #[test]
    fn gpu_scene_extracts_centered_visible_sun_glare_level() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        assert!(session.ordnance_assets.flare.is_some(), "C1M1 assets must bind FLARE.3DO");
        session.sun_bearing = session.cam.angle.wrapping_add(0x8000_0000);
        session.sun_pitch_angle = 0;
        session.celestial_is_sun = true;
        session.camera_system.select_mode(crate::camera::MODE_FULL_SCREEN);
        session.view.pitch = 0;
        session.view.roll = 0;
        session.view.alt = 1024 * WORLD_UNITS_PER_CELL as i64;

        let scene = session.extract_gpu_scene();
        assert_eq!(
            scene.sun_glare_level, 60,
            "a centered unobstructed sun must reproduce the oracle glare row"
        );
    }

    #[test]
    fn gpu_render_draws_actual_c1m1_sun_in_forward_cockpit() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 640, 480);
        assert!(session.celestial_object.is_some(), "C1M1 must bind a celestial object");
        session.advance(&cg_shell::InputState {
            pressed: Vec::new(),
            events: Vec::new(),
            quit: false,
            gamepad: Default::default(),
            mouse_buttons: 0,
            mouse_button_events: 0,
        });
        session.cam.angle = 0x4000_0000;
        session.view.yaw = 0x4000_0000;
        session.camera_system.select_mode(crate::camera::MODE_FORWARD_COCKPIT);

        let scene = session.extract_gpu_scene();
        assert_eq!(
            scene.objects.iter().filter(|part| part.camera_vertices.is_some()).count(),
            1,
            "forward cockpit must extract only the real celestial card"
        );
        let viewport = session.world_viewport_rect();
        let optical_height = session.optical_aperture_height(viewport.h);
        let gpu_viewport = cg_shell::GpuWorldViewport {
            x: viewport.x as u32,
            y: viewport.y as u32,
            width: viewport.w as u32,
            height: viewport.h as u32,
            surface_width: session.frame.width as u32,
            surface_height: session.frame.height as u32,
            source_x: viewport.x,
            source_y: viewport.y,
            source_width: viewport.w,
            source_height: viewport.h,
        };
        let aperture_offset = crate::mission_gpu::projection::aperture_center_offset_ndc(
            viewport.h,
            optical_height,
        );
        let render = |scene: &GpuScene| {
            match crate::mission_gpu::render_scene_offscreen_viewport(
                session.frame.width as u32,
                session.frame.height as u32,
                &session.terrain,
                scene,
                None,
                &session.palette,
                gpu_viewport,
                aperture_offset,
            ) {
                Ok(pixels) => Some(pixels),
                Err(error) if error.contains("no wgpu adapter") => None,
                Err(error) => panic!("GPU real-celestial validation render failed: {error}"),
            }
        };
        let mut without_card = scene.clone();
        without_card.objects.retain(|part| part.camera_vertices.is_none());
        let Some(with_pixels) = render(&scene) else { return };
        let Some(without_pixels) = render(&without_card) else { return };
        let changed = with_pixels
            .chunks_exact(4)
            .zip(without_pixels.chunks_exact(4))
            .filter(|(with, without)| with != without)
            .count();
        assert!(
            changed >= 100,
            "the real C1M1 sun must remain rasterizable at the far-depth sky layer; changed={changed}"
        );
    }

    #[test]
    fn gpu_render_draws_celestial_disc_without_flare_in_forward_cockpit() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        assert!(session.celestial_object.is_some(), "C1M1 must bind a celestial object");
        session.sun_bearing = session.cam.angle.wrapping_add(0x8000_0000);
        session.sun_pitch_angle = 0xf000_0000;
        session.celestial_is_sun = true;
        session.camera_system.select_mode(crate::camera::MODE_FORWARD_COCKPIT);
        session.view.pitch = 0;
        session.view.roll = 0;
        session.view.alt = 32 * WORLD_UNITS_PER_CELL as i64;

        let scene = session.extract_gpu_scene();
        assert_eq!(
            scene.objects.iter().filter(|part| part.camera_vertices.is_some()).count(),
            1,
            "forward cockpit must extract only the celestial card; the oracle camera gate suppresses flare ghosts"
        );
        let viewport = session.world_viewport_rect();
        let optical_height = session.optical_aperture_height(viewport.h);
        let celestial_cam = gpu_celestial_poly_camera(&session, viewport.y, optical_height);
        let projected = cg_render::project_celestial_billboard(
            &celestial_cam,
            session.view.roll as u32,
            session.sun_bearing,
            session.sun_pitch_angle,
            session.frame.width as i64,
            session.frame.height as i64,
        )
        .expect("the artificial high sun must project in the cockpit aperture");
        assert!(
            projected.center_y8 >= viewport.y as i64 * 256
                && projected.center_y8 < (viewport.y + viewport.h) as i64 * 256,
            "test setup must place the disc inside the cockpit aperture: {projected:?} viewport={viewport:?}"
        );

        let mut without_card = scene.clone();
        without_card.objects.retain(|part| part.camera_vertices.is_none());
        let gpu_viewport = cg_shell::GpuWorldViewport {
            x: viewport.x as u32,
            y: viewport.y as u32,
            width: viewport.w as u32,
            height: viewport.h as u32,
            surface_width: session.frame.width as u32,
            surface_height: session.frame.height as u32,
            source_x: viewport.x,
            source_y: viewport.y,
            source_width: viewport.w,
            source_height: viewport.h,
        };
        let aperture_offset = crate::mission_gpu::projection::aperture_center_offset_ndc(
            viewport.h,
            optical_height,
        );
        let render = |scene: &GpuScene| {
            match crate::mission_gpu::render_scene_offscreen_viewport(
                session.frame.width as u32,
                session.frame.height as u32,
                &session.terrain,
                scene,
                None,
                &session.palette,
                gpu_viewport,
                aperture_offset,
            ) {
                Ok(pixels) => Some(pixels),
                Err(error) if error.contains("no wgpu adapter") => None,
                Err(error) => panic!("GPU cockpit celestial validation render failed: {error}"),
            }
        };
        let Some(with_pixels) = render(&scene) else { return };
        let Some(without_pixels) = render(&without_card) else { return };
        let center_x = projected.center_x8.div_euclid(256);
        let center_y = projected.center_y8.div_euclid(256);
        let mut changed = 0usize;
        for y in center_y - 4..=center_y + 4 {
            for x in center_x - 4..=center_x + 4 {
                if x < 0 || y < 0 || x >= session.frame.width as i64 || y >= session.frame.height as i64 {
                    continue;
                }
                let offset = (y as usize * session.frame.width + x as usize) * 4;
                if with_pixels[offset..offset + 4] != without_pixels[offset..offset + 4] {
                    changed += 1;
                }
            }
        }
        assert!(
            changed != 0,
            "the cockpit celestial card must alter the GPU frame when no flare ghosts are present"
        );
    }

    #[test]
    fn gpu_render_draws_extracted_celestial_disc_and_flare_ghosts() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 320, 200);
        if session.celestial_object.is_none() || session.ordnance_assets.flare.is_none() {
            return;
        }
        session.sun_bearing = session.cam.angle.wrapping_add(0x8000_0000);
        session.sun_pitch_angle = 0xf000_0000;
        session.celestial_is_sun = true;
        session.camera_system.select_mode(crate::camera::MODE_FULL_SCREEN);
        session.view.alt = 32 * WORLD_UNITS_PER_CELL as i64;

        let scene = session.extract_gpu_scene();
        assert_eq!(
            scene.objects.iter().filter(|part| part.camera_vertices.is_some()).count(),
            7,
            "the full-screen artificial sun pose must extract one disc plus six flare cards"
        );
        let viewport = session.world_viewport_rect();
        let optical_height = session.optical_aperture_height(viewport.h);
        let celestial_cam = gpu_celestial_poly_camera(&session, viewport.y, optical_height);
        let Some(projected) = cg_render::project_sun_flare_billboard(
            &celestial_cam,
            session.view.roll as u32,
            session.sun_bearing,
            session.sun_pitch_angle,
            session.frame.width as i64,
            session.frame.height as i64,
        ) else {
            return;
        };
        let ghosts = cg_render::sun_flare_ghost_chain(
            projected.center_x8 as i32,
            projected.center_y8 as i32,
            celestial_cam.center_x8 as i32,
            celestial_cam.shear_pivot_y8 as i32,
            projected.scale_seed,
            0,
        );
        let mut with_cards = scene.clone();
        with_cards.sun_glare_level = 0;
        let mut without_cards = scene;
        without_cards
            .objects
            .retain(|part| part.camera_vertices.is_none());
        without_cards.sun_glare_level = 0;
        let render = |scene: &GpuScene| {
            match crate::mission_gpu::render_scene_offscreen(
                session.frame.width as u32,
                session.frame.height as u32,
                &session.terrain,
                scene,
                session.clouds.as_ref(),
                &session.palette,
            ) {
                Ok(pixels) => Some(pixels),
                Err(error) if error.contains("no wgpu adapter") => None,
                Err(error) => panic!("GPU celestial validation render failed: {error}"),
            }
        };
        let Some(with_pixels) = render(&with_cards) else { return };
        let Some(without_pixels) = render(&without_cards) else { return };
        let changed_near = |center_x8: i32, center_y8: i32, radius: i32| {
            let center_x = center_x8.div_euclid(256);
            let center_y = center_y8.div_euclid(256);
            let mut changed = 0usize;
            for y in (center_y - radius)..=(center_y + radius) {
                for x in (center_x - radius)..=(center_x + radius) {
                    if x < 0 || y < 0 || x >= session.frame.width as i32 || y >= session.frame.height as i32 {
                        continue;
                    }
                    let offset = (y as usize * session.frame.width as usize + x as usize) * 4;
                    if with_pixels[offset..offset + 4] != without_pixels[offset..offset + 4] {
                        changed += 1;
                    }
                }
            }
            changed
        };
        let ghost_changes: Vec<_> = ghosts
            .iter()
            .map(|ghost| changed_near(ghost.center_x8, ghost.center_y8, 5))
            .collect();
        assert!(
            changed_near(projected.center_x8 as i32, projected.center_y8 as i32, 8) != 0,
            "the extracted celestial camera-space card must alter the rendered GPU frame near the sun position"
        );
        assert!(
            ghost_changes.iter().filter(|&&changed| changed != 0).count() >= 3,
            "at least three oracle flare-ghost positions must alter the rendered GPU frame; per-ghost changes {ghost_changes:?}"
        );
    }

    #[test]
    fn gpu_scene_consumes_world_view_ordnance() {
        let Some(mut vfs) = asset_vfs() else { return };
        let (mut session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut vfs, "C1M1", 32, 20);
        let mut world_view = MissionView::from_sim(&session.sim);
        let index = world_view
            .objects
            .iter()
            .map(|entry| entry.index)
            .max()
            .unwrap_or(0)
            + 1;
        let mut bullet = helicopter_at_alt(0);
        bullet.behavior = cg_core::object::Behavior::Bullet;
        bullet.generation = 1;
        world_view.objects.push(crate::mission_session::ViewObject {
            index,
            generation: bullet.generation,
            object: bullet,
            type_index: None,
            collision: cg_core::sim::CollisionProfile {
                coarse_radius: 0,
                horizontal_radius: 0,
                lower_extent: 0,
                upper_extent: 0,
                half_length: 0,
                half_width: 0,
            },
            ground_ai: None,
            aircraft_ai: None,
            paint: 0,
            ordnance_owner: None,
            sound_loop: None,
            missile_state: None,
            retired_missile_state: None,
            effect_role: 0,
            effect_frame: 0,
            structure_animation_frame: 0,
        });
        session.mp_mission_view = Some(std::rc::Rc::new(world_view));

        let scene = session.extract_gpu_scene();
        let bullet_model = session
            .ordnance_assets
            .bullet
            .as_ref()
            .expect("C1M1 ordnance assets include the cannon bullet");
        assert!(
            scene
                .objects
                .iter()
                .any(|part| std::rc::Rc::ptr_eq(&part.model, bullet_model) && part.post_cloud),
            "mission-view cannon ordnance is absent from the GPU post-cloud scene layer"
        );
    }

    #[test]
    fn gpu_scene_consumes_world_view_remote_player_positions() {
        let Some(mut vfs) = asset_vfs() else { return };
        let modifiers = crate::net_client::LobbyModifiers::default();
        let (mut session, _palette) = crate::mission_setup::build_mission_session_multiplayer(
            &mut vfs,
            "C1M1",
            32,
            20,
            None,
            2,
            0,
            &modifiers,
        );
        let remote_id = session
            .sim
            .player_slot_object(1)
            .expect("two-player session has a remote pilot");
        let mut world_view = MissionView::from_sim(&session.sim);
        let remote_entry = world_view
            .objects
            .iter_mut()
            .find(|entry| entry.index == remote_id.index)
            .expect("remote pilot exists in the view");
        let moved_x = remote_entry.object.x + 200 * OBJECT_SCALE;
        remote_entry.object.x = moved_x;
        world_view.player_slots[1].efams = true;
        session.mp_mission_view = Some(std::rc::Rc::new(world_view));

        // Put the presentation camera immediately behind the moved remote
        // helicopter and collect the object pass directly. The ordinary
        // extraction camera is still at its pre-sortie origin in this
        // construction-only test, so using it would test spawn visibility
        // culling rather than the network-view data flow under regression.
        let mut scene = session.extract_gpu_scene();
        let world_view = session.mp_mission_view.clone().unwrap();
        let remote_object = world_view
            .object_by_id(remote_id)
            .map(|entry| entry.object.clone())
            .expect("remote pilot exists in the mission view");
        scene.camera_x = remote_object.x;
        scene.camera_z = remote_object.z + 100 * OBJECT_SCALE;
        scene.camera_alt = remote_object.alt;
        scene.yaw = 0;
        scene.objects.clear();
        collect_scene_objects(
            &session,
            &world_view,
            &mut scene,
            session.camera_system.zoom_scalar(),
            32,
        );
        let close_part = scene.objects.iter().any(|part| {
            cg_render::object_delta32(part.x - moved_x).abs() < 50 * OBJECT_SCALE
                && cg_render::object_delta32(part.z - remote_object.z).abs() < 50 * OBJECT_SCALE
        });
        let binding_debug = session
            .object_models
            .iter()
            .find(|binding| binding.id.index == remote_id.index)
            .map(|binding| {
                format!(
                    "binding=({},{}) gen={} type={} verb={} parts={} entry={:?}",
                    binding.id.index,
                    binding.id.generation,
                    remote_id.generation,
                    binding.type_index,
                    binding.plot_verb,
                    binding.parts.len(),
                    world_view.object(remote_id.index).map(|entry| {
                        (entry.generation, entry.type_index, entry.object.alive, entry.object.x, entry.object.z, entry.object.alt)
                    }),
                )
            })
            .unwrap_or_else(|| "no remote binding".to_string());
        let remote_binding = session
            .object_models
            .iter()
            .find(|binding| binding.id == remote_id)
            .expect("remote pilot has a COMA render binding");
        let efams_model = remote_binding
            .parts
            .iter()
            .find(|part| part.assembly.part_index == 18)
            .map(|part| part.model.clone())
            .expect("COMA object assembly includes the EFAMS part");
        assert!(
            scene
                .objects
                .iter()
                .any(|part| std::rc::Rc::ptr_eq(&part.model, &efams_model)),
            "remote player EFAMS loadout is absent from the GPU scene"
        );
        assert!(
            close_part,
            "no remote player part followed the network view: moved=({moved_x},{}) camera=({},{},{}) {} parts={:?}",
            remote_object.z,
            scene.camera_x,
            scene.camera_z,
            scene.camera_alt,
            binding_debug,
            scene
                .objects
                .iter()
                .rev()
                .take(24)
                .map(|part| (part.x, part.z, part.y))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn grounded_center_origin_helicopter_is_not_airborne() {
        let terrain = 100 * FOOT;
        let lower_extent = -12 * FOOT;
        let contact_plane = terrain - lower_extent;
        let object = helicopter_at_alt(contact_plane);

        assert!(!unpowered_rotor_airborne(&object, terrain, lower_extent));
    }

    #[test]
    fn helicopter_clear_of_contact_plane_is_airborne() {
        let terrain = 100 * FOOT;
        let lower_extent = -12 * FOOT;
        let contact_plane = terrain - lower_extent;
        let clearance = (WORLD_UNITS_PER_CELL * 0.5) as i64;
        let object = helicopter_at_alt(contact_plane + clearance + 1);

        assert!(unpowered_rotor_airborne(&object, terrain, lower_extent));
    }

    #[test]
    fn ground_contact_latch_suppresses_unpowered_rotor_fallback() {
        let terrain = 100 * FOOT;
        let lower_extent = -12 * FOOT;
        let mut object = helicopter_at_alt(terrain + 100 * FOOT);
        object.dynamics.ground_contact_prev = true;

        assert!(!unpowered_rotor_airborne(&object, terrain, lower_extent));
    }

    #[test]
    fn c1m1_route_zero_helicopters_do_not_use_unpowered_airborne_fallback() {
        let archive = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../game/install/Resource.pff");
        let Ok(file) = std::fs::File::open(&archive) else {
            eprintln!("skipping: {} not present", archive.display());
            return;
        };
        let mut assets = cg_asset::pff::Pff::open(std::io::BufReader::new(file)).unwrap();
        let (session, _palette) =
            crate::mission_setup::build_mission_session_sized(&mut assets, "C1M1", 32, 20);
        let mut parked = 0;
        for (index, object) in session.sim.objects.iter_indexed() {
            if object.behavior != cg_core::object::Behavior::Helicopter
                || object.dynamics.rotor_rail != 0
                || object.dynamics.rotor_angle != 0
            {
                continue;
            }
            let id = cg_core::object::ObjectId {
                index,
                generation: object.generation,
            };
            let Some(ai_state) = session.sim.aircraft_ai_state(id) else {
                continue;
            };
            if ai_state.route != 0 {
                continue;
            }
            let ground = session
                .terrain
                .direct_height_world(object.x as i32, object.z as i32) as i64;
            let lower_extent = session.sim.collision_profile_at(index, object).lower_extent;
            assert!(
                !unpowered_rotor_airborne(object, ground, lower_extent),
                "route-zero helicopter slot {index} is at its contact plane"
            );
            parked += 1;
        }
        assert!(parked > 0, "C1M1 should contain a route-zero helicopter");
    }

}
