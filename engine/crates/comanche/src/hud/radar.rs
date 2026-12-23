use super::*;

// ---------------------------------------------------------------------------
// Round radar scope (oracle 004b137e/004b21dc/004b226f/004b2322)
// ---------------------------------------------------------------------------

/// Unhalved fixed world-space span used by the round radar object cull and
/// reciprocal setup.
pub const RADAR_WORLD_SPAN: u32 = (cg_mission::position_units_for_feet(4_999) / 2) as u32;

/// Presentation aspect factor for the radar scope in Q16. The retail
/// `DAT_004e4258` chain was a physical non-square-pixel correction;
/// framebuffers already have square pixels, so the live scope uses unity at
/// every resolution. At native 4:3 this is identical to the oracle value
/// captured as a true 53-pixel-radius circle.
pub fn radar_scope_aspect_q16(width: usize, height: usize) -> i64 {
    i64::from(cg_render::camera::aspect_y(width as i64, height as i64))
}

/// Inclusive screen-space shell bounds and radii from oracle 004b137e.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RadarScopeGeometry {
    pub center_x: i32,
    pub center_y: i32,
    pub radius_x: i32,
    pub radius_y: i32,
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
    pub aspect_q16: i64,
}

/// Exact integer shift chain for the round radar shell. The width register is
/// the indexed framebuffer pitch; this renderer's pitch equals pixel width.
pub fn radar_scope_geometry(width: usize, height: usize) -> RadarScopeGeometry {
    let width_px = width as i32;
    let height_px = height as i32;
    let center_x = width_px - (width_px >> 3);
    let center_y = height_px >> 2;
    let base_radius = ((width_px >> 3) * 3) >> 2;
    let radius_x = base_radius - (base_radius >> 3);
    let aspect_q16 = radar_scope_aspect_q16(width, height);
    let radius_y = ((i64::from(radius_x) * aspect_q16) >> 16) as i32;
    RadarScopeGeometry {
        center_x,
        center_y,
        radius_x,
        radius_y,
        left: center_x - radius_x,
        right: center_x + radius_x,
        top: center_y - radius_y,
        bottom: center_y + radius_y,
        aspect_q16,
    }
}

/// Oracle dotted-diameter cadence: after inclusive clipping the remaining
/// count starts at the clipped length and a pixel plots when bit 2 of that
/// remaining count is set. Consequently the final three geometric pixels are
/// never plotted, regardless of endpoint parity.
fn draw_radar_dotted_horizontal(
    frame: &mut Frame,
    mut clip_left: i32,
    mut clip_right: i32,
    pixel_y: i32,
    pen: u8,
) {
    if pixel_y < 0 || pixel_y >= frame.height as i32 || frame.width == 0 {
        return;
    }
    if clip_left > clip_right {
        std::mem::swap(&mut clip_left, &mut clip_right);
    }
    clip_left = clip_left.max(0);
    clip_right = clip_right.min(frame.width as i32 - 1);
    if clip_left > clip_right {
        return;
    }
    let run_length = clip_right - clip_left + 1;
    for offset in 0..run_length {
        if ((run_length - offset) & 4) != 0 {
            plot_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                clip_left + offset,
                pixel_y,
                pen,
            );
        }
    }
}

fn draw_radar_dotted_vertical(
    frame: &mut Frame,
    column_x: i32,
    mut clip_top: i32,
    mut clip_bottom: i32,
    pen: u8,
) {
    if column_x < 0 || column_x >= frame.width as i32 || frame.height == 0 {
        return;
    }
    if clip_top > clip_bottom {
        std::mem::swap(&mut clip_top, &mut clip_bottom);
    }
    clip_top = clip_top.max(0);
    clip_bottom = clip_bottom.min(frame.height as i32 - 1);
    if clip_top > clip_bottom {
        return;
    }
    let run_length = clip_bottom - clip_top + 1;
    for offset in 0..run_length {
        if ((run_length - offset) & 4) != 0 {
            plot_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                column_x,
                clip_top + offset,
                pen,
            );
        }
    }
}

/// Post-clip fixed-point DDA rasterizer used by oracle vector primitive
/// 00452240. This deliberately is not the textbook Bresenham error update.
pub fn draw_oracle_dda_line_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x_start: i32,
    y_start: i32,
    x_end: i32,
    y_end: i32,
    pen: u8,
) {
    let Some((x_start, y_start, x_end, y_end)) =
        clip_line(width, height, x_start, y_start, x_end, y_end)
    else {
        return;
    };
    let delta_x = (x_end - x_start).abs();
    let delta_y = (y_end - y_start).abs();
    let step_x = if x_end >= x_start { 1 } else { -1 };
    let step_y = if y_end >= y_start { 1 } else { -1 };
    let mut cursor_x = x_start;
    let mut cursor_y = y_start;
    if delta_x == delta_y {
        for _ in 0..=delta_x {
            plot_indexed(
                pixels,
                stride,
                width,
                height,
                cursor_x,
                cursor_y,
                pen,
            );
            cursor_x += step_x;
            cursor_y += step_y;
        }
    } else if delta_x > delta_y {
        let fraction_step = ((u64::from(delta_y as u32)) << 32) / u64::from(delta_x as u32);
        let mut fraction_acc = 1u32 << 31;
        for _ in 0..=delta_x {
            plot_indexed(
                pixels,
                stride,
                width,
                height,
                cursor_x,
                cursor_y,
                pen,
            );
            cursor_x += step_x;
            let (next, carry) = fraction_acc.overflowing_add(fraction_step as u32);
            fraction_acc = next;
            if carry {
                cursor_y += step_y;
            }
        }
    } else {
        let fraction_step = ((u64::from(delta_x as u32)) << 32) / u64::from(delta_y as u32);
        let mut fraction_acc = 1u32 << 31;
        for _ in 0..=delta_y {
            plot_indexed(
                pixels,
                stride,
                width,
                height,
                cursor_x,
                cursor_y,
                pen,
            );
            cursor_y += step_y;
            let (next, carry) = fraction_acc.overflowing_add(fraction_step as u32);
            fraction_acc = next;
            if carry {
                cursor_x += step_x;
            }
        }
    }
}

fn radar_trig_sin31(angle: u32) -> i32 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 | 2 => 0,
            1 => i32::MAX,
            _ => -i32::MAX,
        }
    } else {
        (cg_render::voxel_sin(angle) * 2).clamp(-i64::from(i32::MAX), i64::from(i32::MAX)) as i32
    }
}

fn radar_trig_cos31(angle: u32) -> i32 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 => i32::MAX,
            2 => -i32::MAX,
            _ => 0,
        }
    } else {
        (cg_render::voxel_cos(angle) * 2).clamp(-i64::from(i32::MAX), i64::from(i32::MAX)) as i32
    }
}

/// Fixed reciprocal/rotation state produced by oracle 004b21dc.
#[derive(Debug, Clone, Copy)]
pub struct RadarTransform {
    pub geometry: RadarScopeGeometry,
    pub sin_scale: i32,
    pub cos_scale: i32,
}

pub fn radar_transform(width: usize, height: usize, camera_yaw: u32) -> Option<RadarTransform> {
    let geometry = radar_scope_geometry(width, height);
    let diameter = u32::try_from(geometry.radius_x * 2).ok()?;
    if diameter == 0 {
        return None;
    }
    let world_per_pixel = RADAR_WORLD_SPAN / diameter;
    if world_per_pixel == 0 {
        return None;
    }
    let reciprocal = ((1u64 << 32) / u64::from(world_per_pixel)) as u32 as i32;
    Some(RadarTransform {
        geometry,
        sin_scale: cg_mission::signed_high_product(radar_trig_sin31(camera_yaw), reciprocal),
        cos_scale: cg_mission::signed_high_product(radar_trig_cos31(camera_yaw), reciprocal),
    })
}

#[inline]
fn radar_pseudoabs32(value: i32) -> u32 {
    (value ^ (value >> 31)) as u32
}

/// Coarse unsigned pseudoabs and octagonal rejection from oracle 004b226f.
pub fn radar_coarse_in_range(delta_x: i32, delta_z: i32) -> bool {
    let abs_x = radar_pseudoabs32(delta_x);
    let abs_z = radar_pseudoabs32(delta_z);
    if abs_x > RADAR_WORLD_SPAN || abs_z > RADAR_WORLD_SPAN {
        return false;
    }
    let smaller = abs_x.min(abs_z);
    let larger = abs_x.max(abs_z);
    larger.wrapping_add((smaller >> 4).wrapping_mul(5)) <= RADAR_WORLD_SPAN
}

/// Project a signed wrapping radar delta. Only the resulting center point is
/// clipped; blip pixels are direct framebuffer writes in the oracle.
pub fn radar_project_delta(
    transform: &RadarTransform,
    delta_x: i32,
    delta_z: i32,
) -> Option<(i32, i32)> {
    let geometry = transform.geometry;
    let projected_y_raw = cg_mission::signed_high_product(transform.cos_scale, delta_z)
        .wrapping_add(cg_mission::signed_high_product(transform.sin_scale, delta_x));
    let y_offset = ((i64::from(projected_y_raw) * geometry.aspect_q16) >> 16) as i32;
    let projected_y = geometry.center_y.wrapping_add(y_offset);
    if projected_y < geometry.top || projected_y > geometry.bottom {
        return None;
    }
    let projected_x_raw = cg_mission::signed_high_product(transform.cos_scale, delta_x)
        .wrapping_sub(cg_mission::signed_high_product(transform.sin_scale, delta_z));
    let projected_x = geometry.center_x.wrapping_add(projected_x_raw);
    if projected_x < geometry.left || projected_x > geometry.right {
        return None;
    }
    Some((projected_x, projected_y))
}

/// Oracle radar eligibility gate. Class 6 bypasses only the objective-count/
/// high-priority filter; bit 0x02 remains mandatory for every object.
pub fn radar_object_eligible(
    flags: u32,
    type_class: Option<u8>,
    mission_remaining_count: i32,
) -> bool {
    if flags & cg_core::object_flags::COLLIDABLE == 0 {
        return false;
    }
    type_class == Some(6) || mission_remaining_count != 0 || flags & cg_core::object_flags::HIGH_PRIORITY_TARGET != 0
}

/// Exact non-projectile primary/secondary overwrite chain from oracle
/// 004b2322. The returned tuple is `(primary, secondary)`.
pub fn radar_blip_colors(object: &RadarObject, player_slot: usize, pens: RadarPens) -> (u8, u8) {
    let mut primary = pens.yellow;
    if object.flags & cg_core::object_flags::HIGH_PRIORITY_TARGET != 0 {
        primary = pens.green;
        if object.flags & cg_core::object_flags::BAD_TEAM_GOOD_TARGET != 0 {
            primary = pens.yellow;
            if object.flags & cg_core::object_flags::AIRBORNE != 0 {
                primary = pens.salmon;
            }
        }
    }
    if object.is_wingman || object.slot < 10 {
        primary = pens.cyan;
    }
    let mut secondary = pens.black;
    if object.mission_remaining_count != 0 {
        secondary = pens.orange;
    }
    if object.slot == player_slot {
        primary = pens.white;
    }
    (primary, secondary)
}

// Shape rows are expanded below into byte-exact bounded grids. Role 1 is
// primary and role 0 secondary; coordinates are relative to the clipped center.
const NORMAL_SMALL: &[(i8, i8, u8)] = &[
    (0, -2, 0),
    (-1, -1, 0),
    (0, -1, 1),
    (1, -1, 0),
    (-2, 0, 0),
    (-1, 0, 1),
    (0, 0, 1),
    (1, 0, 1),
    (2, 0, 0),
    (-1, 1, 0),
    (0, 1, 1),
    (1, 1, 0),
    (0, 2, 0),
];
const NORMAL_LARGE: &[(i8, i8, u8)] = &[
    (-1, -2, 0),
    (0, -2, 0),
    (1, -2, 0),
    (-2, -1, 0),
    (-1, -1, 1),
    (0, -1, 1),
    (1, -1, 1),
    (2, -1, 0),
    (-2, 0, 0),
    (-1, 0, 1),
    (0, 0, 1),
    (1, 0, 1),
    (2, 0, 0),
    (-2, 1, 0),
    (-1, 1, 1),
    (0, 1, 1),
    (1, 1, 1),
    (2, 1, 0),
    (-1, 2, 0),
    (0, 2, 0),
    (1, 2, 0),
];
const CLASS6_SMALL: &[(i8, i8, u8)] = &[
    (-1, -2, 0),
    (0, -2, 0),
    (1, -2, 0),
    (-2, -1, 0),
    (-1, -1, 1),
    (0, -1, 0),
    (1, -1, 1),
    (2, -1, 0),
    (-2, 0, 0),
    (-1, 0, 1),
    (0, 0, 1),
    (1, 0, 1),
    (2, 0, 0),
    (-2, 1, 0),
    (-1, 1, 1),
    (0, 1, 0),
    (1, 1, 1),
    (2, 1, 0),
    (-1, 2, 0),
    (0, 2, 0),
    (1, 2, 0),
];
const CLASS6_LARGE: &[(i8, i8, u8)] = &[
    (-1, -3, 0),
    (0, -3, 0),
    (1, -3, 0),
    (-2, -2, 0),
    (-1, -2, 1),
    (0, -2, 0),
    (1, -2, 1),
    (2, -2, 0),
    (-3, -1, 0),
    (-2, -1, 0),
    (-1, -1, 1),
    (0, -1, 0),
    (1, -1, 1),
    (2, -1, 0),
    (3, -1, 0),
    (-3, 0, 0),
    (-2, 0, 0),
    (-1, 0, 1),
    (0, 0, 1),
    (1, 0, 1),
    (2, 0, 0),
    (3, 0, 0),
    (-3, 1, 0),
    (-2, 1, 0),
    (-1, 1, 1),
    (0, 1, 0),
    (1, 1, 1),
    (2, 1, 0),
    (3, 1, 0),
    (-2, 2, 0),
    (-1, 2, 1),
    (0, 2, 0),
    (1, 2, 1),
    (2, 2, 0),
    (-1, 3, 0),
    (0, 3, 0),
    (1, 3, 0),
];

/// Byte-exact bounded radar blip topology. Small applies when the framebuffer
/// pitch is `<0x200`; large when it is `>=0x200`.
pub fn radar_blip_shape(class6: bool, large_pitch: bool) -> &'static [(i8, i8, u8)] {
    match (class6, large_pitch) {
        (false, false) => NORMAL_SMALL,
        (false, true) => NORMAL_LARGE,
        (true, false) => CLASS6_SMALL,
        (true, true) => CLASS6_LARGE,
    }
}

fn plot_radar_blip_pixel(frame: &mut Frame, x: i32, y: i32, pen: u8) {
    // The oracle writes through a center address with byte offsets and does
    // not re-clip individual blip pixels. In all nondegenerate oracle modes
    // the scope inset keeps those writes inside the framebuffer; retaining a
    // bounds test here only prevents memory corruption in synthetic tiny
    // frames without changing any supported-mode pixel.
    plot_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        x,
        y,
        pen,
    );
}

/// Round radar scope shell, object scan, terrain masking, threat lines, and
/// byte-exact blip pass. The caller invokes it in the detail!=1 HUD group.
pub fn draw_radar_scope(
    frame: &mut Frame,
    colors: HudColors,
    input: &RadarScopeInput<'_>,
    tick: i64,
) {
    let Some(transform) = radar_transform(frame.width, frame.height, input.camera_yaw) else {
        return;
    };
    let geometry = transform.geometry;

    // Draw order is byte-significant: optional inner warning ellipse, outer
    // ellipse, horizontal dotted diameter, vertical dotted diameter, blips.
    if tick & (1 << 4) != 0 && input.player_slot < 10 && input.paint_timer != 0 {
        draw_ellipse_oracle_aspect_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            geometry.center_x,
            geometry.center_y,
            geometry.radius_x - 3,
            geometry.aspect_q16,
            input.pens.salmon,
        );
    }
    draw_ellipse_oracle_aspect_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        geometry.center_x,
        geometry.center_y,
        geometry.radius_x,
        geometry.aspect_q16,
        colors.primary,
    );
    draw_radar_dotted_horizontal(
        frame,
        geometry.left,
        geometry.right,
        geometry.center_y,
        colors.primary,
    );
    draw_radar_dotted_vertical(
        frame,
        geometry.center_x,
        geometry.top,
        geometry.bottom,
        colors.primary,
    );

    for object in input.objects {
        if !radar_object_eligible(
            object.flags,
            object.type_class,
            object.mission_remaining_count,
        ) {
            continue;
        }
        let delta_x = object.x.wrapping_sub(input.player_x);
        let delta_z = object.z.wrapping_sub(input.player_z);
        if !radar_coarse_in_range(delta_x, delta_z) {
            continue;
        }
        let Some((blip_x, blip_y)) = radar_project_delta(&transform, delta_x, delta_z) else {
            continue;
        };
        if input.terrain_mask && !object.terrain_visible {
            continue;
        }
        if object.target_link == input.player_slot as i32 {
            // Reverse threat link: object targeting the player. This is a
            // salmon line to ownship at the scope center, not a lock marker.
            draw_oracle_dda_line_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                blip_x,
                blip_y,
                geometry.center_x,
                geometry.center_y,
                input.pens.salmon,
            );
        }
        if object.flags & cg_core::object_flags::ORDNANCE != 0 {
            plot_radar_blip_pixel(frame, blip_x, blip_y, input.pens.yellow);
            continue;
        }
        let (primary, secondary) = radar_blip_colors(object, input.player_slot, input.pens);
        let is_class6 = object.type_class == Some(6);
        for &(offset_x, offset_y, pen_role) in radar_blip_shape(is_class6, frame.width >= 512)
        {
            plot_radar_blip_pixel(
                frame,
                blip_x.wrapping_add(i32::from(offset_x)),
                blip_y.wrapping_add(i32::from(offset_y)),
                if pen_role != 0 { primary } else { secondary },
            );
        }
    }
}
