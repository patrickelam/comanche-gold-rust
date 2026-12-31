use super::*;
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    oracle_angle_degrees_signed as degrees,
};

// ---------------------------------------------------------------------------
// Weapon-specific projected sights (hud-geometry-spec §2, oracle 004b0800)
// ---------------------------------------------------------------------------

/// Cannon envelope test, state 0, byte-exact comparisons of spec §2.1. The
/// inputs are the oracle rotation/rate triple values `DAT_0047cd80`,
/// `DAT_0047ad80`, `DAT_00478d80`, `DAT_00472d80` for the player; their exact
/// axis attribution is part of the flight-model decode, so callers wire them
/// once the flight-model state is mapped.
pub fn cannon_in_envelope(cd80: i32, ad80: i32, d78d80: i32, d72d80: i32) -> bool {
    cd80 > -degrees(45)
        && cd80 < degrees(20)
        && ad80 > -degrees(45)
        && ad80 < degrees(45)
        && (cd80 - d78d80).abs() <= degree_fraction(1, 2)
        && (ad80 - d72d80).abs() <= degree_fraction(1, 2)
}

/// Rocket envelope test, state 1. `incoming` is the oracle's live eax value.
/// Fresh byte decode of dispatcher 004b15c1..004b15da plus color helper
/// 004b187f shows that eax is the primary HUD pen byte selected immediately
/// before the call, not a flight-model rotation value; because that pen byte
/// is small, the nominal ±0x0aaaaaa0 test ordinarily always passes. The
/// byte-exact comparisons are retained regardless.
pub fn rockets_in_envelope(incoming: i32, d76d80: i32, d74d80: i32, ad80: i32) -> bool {
    incoming > -degrees(15)
        && incoming < degrees(15)
        && (d76d80 - d74d80).abs() <= degrees(1)
        && ad80.abs() <= degrees(2)
}

/// Stinger envelope test, state 2. No shape is drawn even when inside.
pub fn stingers_in_envelope(cd80: i32, ad80: i32) -> bool {
    cd80.abs() <= degrees(20) && ad80.abs() <= degrees(20)
}

/// Hellfire envelope test, state 3.
pub fn hellfires_in_envelope(cd80: i32, ad80: i32) -> bool {
    cd80.abs() <= degrees(13) && ad80.abs() <= degrees(23)
}

/// Cannon projected sight, spec §2.2: a full rectangle of half-size
/// `(width+0x40)>>7` × `(height+0x40)>>7` centred on the projected aim point,
/// with horizontal ticks extending outward left and right at the vertical
/// midpoint and a single vertical tick extending upward from the box top.
/// There is no downward tick and no centre pixel.
pub(crate) fn draw_cannon_sight(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
) {
    let (frame_width, frame_height) = (frame.width, frame.height);
    let half_width = ((frame_width as i32) + 64) >> 7;
    let half_height = ((frame_height as i32) + 64) >> 7;
    let (left, right) = (center_x - half_width, center_x + half_width);
    let (top, bottom) = (center_y - half_height, center_y + half_height);
    draw_rect_outline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left,
        top,
        right,
        bottom,
        colors.primary,
    );
    let tick_half_width = (right - left) >> 1;
    let tick_half_height = (bottom - top) >> 1;
    let box_mid_y = (top + bottom) >> 1;
    let box_mid_x = (left + right) >> 1;
    draw_hline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left - tick_half_width,
        left,
        box_mid_y,
        colors.primary,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        right,
        right + tick_half_width,
        box_mid_y,
        colors.primary,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        box_mid_x,
        top - tick_half_height,
        top,
        colors.primary,
    );
}

// ---------------------------------------------------------------------------
// Player-ground ballistic gun sights
// ---------------------------------------------------------------------------

/// Medium-autocannon holdover rows in yards. The plain dots sit directly on
/// the reticle centerline below the stock cannon box.
const MEDIUM_DROP_ROWS_YARDS: [i64; 4] = [100, 200, 300, 400];
/// Heavy direct-fire holdover rows in yards. These are deliberately sparse
/// compared with sniper-style Christmas-tree sights.
const HEAVY_DROP_ROWS_YARDS: [i64; 4] = [200, 400, 600, 800];
const GROUND_SIGHT_REFERENCE_DISTANCE: i64 = (32 * cg_core::flight::CELL_UNITS) as i64;
const GROUND_SIGHT_PROBE_RADIANS: f64 = std::f64::consts::PI / 90.0;

fn range_units_for_yards(yards: i64) -> i64 {
    yards * 3 * cg_mission::POSITION_UNITS_PER_FOOT
}

/// Level-shot angular holdover for one nominal range row. The drop magnitude
/// comes from the same discrete tick integral as live direct-fire ordnance,
/// so tuning `GroundWeaponProfile::muzzle_velocity` reshapes the reticle
/// exactly the way it reshapes the projectile arc.
pub(crate) fn ground_drop_angle_for_yards(yards: i64, muzzle_velocity: i32) -> f64 {
    let range = range_units_for_yards(yards);
    let drop = cg_core::sim::direct_fire_ballistic_drop(range, muzzle_velocity);
    (drop as f64 / range as f64).atan()
}

/// Local screen-space orientation basis at the projected barrel direction.
/// `down` represents gravity drop in the sight plane; `right` is the matching
/// lateral direction. Ballistic positions themselves are projected exactly;
/// these unit lanes only orient fixed-size tick marks without making the
/// marks part of the ballistic calibration.
#[derive(Debug, Clone, Copy)]
struct GroundReticleBasis {
    down_unit_x: f64,
    down_unit_y: f64,
    right_unit_x: f64,
    right_unit_y: f64,
}

impl GroundReticleBasis {
    fn offset_pixels(&self, point: (i32, i32), right_pixels: f64, down_pixels: f64) -> (i32, i32) {
        (
            (f64::from(point.0)
                + self.right_unit_x * right_pixels
                + self.down_unit_x * down_pixels)
                .round() as i32,
            (f64::from(point.1)
                + self.right_unit_y * right_pixels
                + self.down_unit_y * down_pixels)
                .round() as i32,
        )
    }
}

/// Ballistic sight reference point in world spherical coordinates. The
/// barrel direction is decomposed into horizontal azimuth and elevation;
/// holdover subtracts elevation about the world-horizontal axis and lead
/// changes azimuth about the world vertical axis. This deliberately does
/// not bias the turret's pitch/yaw joint angles: those axes rotate with the
/// hull, which would tilt the gravity ladder whenever the chassis sits on
/// sloped ground.
fn ballistic_ground_sight_world_point(
    input: &HudInput<'_>,
    turret_yaw: u32,
    turret_pitch: u32,
    drop_radians: f64,
    lateral_radians: f64,
) -> (i64, i64, i64) {
    let (center_x, center_alt, center_z) = ground_turret_sight_world_point(
        input.player,
        input.camera_position,
        GROUND_SIGHT_REFERENCE_DISTANCE,
        turret_yaw,
        turret_pitch,
    );
    let (camera_x, camera_z, camera_alt) = input.camera_position;
    let dx = (center_x - camera_x) as f64;
    let dy = (center_alt - camera_alt) as f64;
    let dz = (center_z - camera_z) as f64;
    let horizontal = (dx * dx + dz * dz).sqrt();
    let length = (dx * dx + dy * dy + dz * dz).sqrt();
    if horizontal < 1.0 || length < 1.0 {
        return (center_x, center_alt, center_z);
    }
    let azimuth = dx.atan2(dz) + lateral_radians;
    let elevation = dy.atan2(horizontal) - drop_radians;
    let adjusted_horizontal = length * elevation.cos();
    let offset_x = (adjusted_horizontal * azimuth.sin()).round() as i64;
    let offset_y = (length * elevation.sin()).round() as i64;
    let offset_z = (adjusted_horizontal * azimuth.cos()).round() as i64;
    (
        cg_render::object_position32(camera_x + offset_x),
        camera_alt + offset_y,
        cg_render::object_position32(camera_z + offset_z),
    )
}

fn project_ballistic_ground_sight_point(
    input: &HudInput<'_>,
    turret_yaw: u32,
    turret_pitch: u32,
    drop_radians: f64,
    lateral_radians: f64,
) -> Option<(i32, i32)> {
    let (aim_x, aim_alt, aim_z) = ballistic_ground_sight_world_point(
        input,
        turret_yaw,
        turret_pitch,
        drop_radians,
        lateral_radians,
    );
    (input.project_world)(aim_x, aim_alt, aim_z)
}

fn ground_reticle_basis(
    input: &HudInput<'_>,
    turret_yaw: u32,
    turret_pitch: u32,
    center: (i32, i32),
) -> Option<GroundReticleBasis> {
    let down_probe = project_ballistic_ground_sight_point(
        input,
        turret_yaw,
        turret_pitch,
        GROUND_SIGHT_PROBE_RADIANS,
        0.0,
    )?;
    let right_probe = project_ballistic_ground_sight_point(
        input,
        turret_yaw,
        turret_pitch,
        0.0,
        GROUND_SIGHT_PROBE_RADIANS,
    )?;
    let raw_down_x = f64::from(down_probe.0 - center.0);
    let raw_down_y = f64::from(down_probe.1 - center.1);
    let raw_right_x = f64::from(right_probe.0 - center.0);
    let raw_right_y = f64::from(right_probe.1 - center.1);
    let down_len = (raw_down_x * raw_down_x + raw_down_y * raw_down_y).sqrt();
    let right_len = (raw_right_x * raw_right_x + raw_right_y * raw_right_y).sqrt();
    if down_len < 0.25 || right_len < 0.25 {
        return None;
    }
    Some(GroundReticleBasis {
        down_unit_x: raw_down_x / down_len,
        down_unit_y: raw_down_y / down_len,
        right_unit_x: raw_right_x / right_len,
        right_unit_y: raw_right_y / right_len,
    })
}

fn draw_reticle_line(frame: &mut Frame, pen: u8, p0: (i32, i32), p1: (i32, i32)) {
    draw_line_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        p0.0,
        p0.1,
        p1.0,
        p1.1,
        pen,
    );
}

fn draw_bold_reticle_dot(frame: &mut Frame, pen: u8, point: (i32, i32)) {
    for dy in -1..=1 {
        for dx in -1..=1 {
            plot_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                point.0 + dx,
                point.1 + dy,
                pen,
            );
        }
    }
}

fn draw_horizontal_reticle_tick(
    frame: &mut Frame,
    pen: u8,
    basis: &GroundReticleBasis,
    center: (i32, i32),
    half_width: i32,
) {
    let left = basis.offset_pixels(center, -f64::from(half_width), 0.0);
    let right = basis.offset_pixels(center, f64::from(half_width), 0.0);
    draw_reticle_line(frame, pen, left, right);
}

fn draw_medium_ground_gun_reticle(
    frame: &mut Frame,
    colors: HudColors,
    input: &HudInput<'_>,
    turret_yaw: u32,
    turret_pitch: u32,
    muzzle_velocity: i32,
) {
    for yards in MEDIUM_DROP_ROWS_YARDS {
        let drop = ground_drop_angle_for_yards(yards, muzzle_velocity);
        if let Some(point) =
            project_ballistic_ground_sight_point(input, turret_yaw, turret_pitch, drop, 0.0)
        {
            draw_bold_reticle_dot(frame, colors.secondary, point);
        }
    }
}

fn draw_heavy_ground_gun_reticle(
    frame: &mut Frame,
    colors: HudColors,
    input: &HudInput<'_>,
    center: (i32, i32),
    turret_yaw: u32,
    turret_pitch: u32,
    basis: &GroundReticleBasis,
    muzzle_velocity: i32,
) {
    let metric_scale = ((frame.width as i32) + 64) >> 7;
    // Compact battle-zero arms: deliberately much shorter than the stock
    // cannon box's outward ticks, leaving the tree below as the heavy gun's
    // visual identity.
    draw_horizontal_reticle_tick(frame, colors.primary, basis, center, metric_scale + 2);

    let mut spine_top = center;
    for (row_index, yards) in HEAVY_DROP_ROWS_YARDS.iter().copied().enumerate() {
        let drop = ground_drop_angle_for_yards(yards, muzzle_velocity);
        let Some(row_center) =
            project_ballistic_ground_sight_point(input, turret_yaw, turret_pitch, drop, 0.0)
        else {
            continue;
        };
        draw_reticle_line(frame, colors.secondary, spine_top, row_center);
        draw_horizontal_reticle_tick(
            frame,
            colors.secondary,
            basis,
            row_center,
            metric_scale + row_index as i32,
        );
        spine_top = row_center;
    }
}

fn draw_ground_cannon_sight(
    frame: &mut Frame,
    colors: HudColors,
    input: &HudInput<'_>,
    center_x: i32,
    center_y: i32,
    turret_yaw: u32,
    turret_pitch: u32,
) {
    let Some(sight) = input.ground_gun_sight else {
        draw_cannon_sight(frame, colors, center_x, center_y);
        return;
    };
    match sight.class {
        cg_core::GroundCannonClass::Light => {
            draw_cannon_sight(frame, colors, center_x, center_y);
        }
        cg_core::GroundCannonClass::Medium => {
            draw_cannon_sight(frame, colors, center_x, center_y);
            draw_medium_ground_gun_reticle(
                frame,
                colors,
                input,
                turret_yaw,
                turret_pitch,
                sight.muzzle_velocity,
            );
        }
        cg_core::GroundCannonClass::Heavy => {
            if let Some(basis) =
                ground_reticle_basis(input, turret_yaw, turret_pitch, (center_x, center_y))
            {
                draw_heavy_ground_gun_reticle(
                    frame,
                    colors,
                    input,
                    (center_x, center_y),
                    turret_yaw,
                    turret_pitch,
                    &basis,
                    sight.muzzle_velocity,
                );
            } else {
                draw_cannon_sight(frame, colors, center_x, center_y);
            }
        }
    }
}

/// Rocket steering cue, spec §2.3: an exact I-beam - horizontal lines across
/// the full width at top and bottom plus one vertical centre line. Half-size
/// is `(width+0x40)>>7` horizontally and `(height+0x20)>>6` vertically.
pub(crate) fn draw_rocket_ibeam(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
) {
    let (frame_width, frame_height) = (frame.width, frame.height);
    let half_width = ((frame_width as i32) + 64) >> 7;
    let half_height = ((frame_height as i32) + 32) >> 6;
    let (left, right) = (center_x - half_width, center_x + half_width);
    let (top, bottom) = (center_y - half_height, center_y + half_height);
    draw_hline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left,
        right,
        top,
        colors.primary,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left,
        right,
        bottom,
        colors.primary,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        (left + right) >> 1,
        top,
        bottom,
        colors.primary,
    );
}

/// Byte-exact dimensions of the fixed boresight reference drawn by oracle
/// 004afa16: `(inner_gap, outward_arm, downward_tick)`. The shifts are plain
/// unsigned screen-width/height shifts followed by increments:
/// `(width>>8)+1`, `(width>>6)+1`, `(height>>7)+1`.
pub fn boresight_reference_metrics(screen_width: i32, screen_height: i32) -> (i32, i32, i32) {
    (
        (screen_width >> 8) + 1,
        (screen_width >> 6) + 1,
        (screen_height >> 7) + 1,
    )
}

/// Fixed boresight reference shape, oracle 004afa16 bytes
/// 004afa70..004afb0a. At the projected centre `(sx,sy)` this is two
/// horizontal reference arms outside a centre gap, plus a downward tick at
/// each inner arm endpoint. There is no centre pixel, no upward tick, and no
/// horizontal line across the gap.
pub(crate) fn draw_boresight_reference_shape(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
) {
    let (frame_width, frame_height) = (frame.width, frame.height);
    let (inner_gap, outward_arm, downward_tick) =
        boresight_reference_metrics(frame_width as i32, frame_height as i32);
    let left_inner = center_x - inner_gap;
    let right_inner = center_x + inner_gap;
    draw_hline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left_inner - outward_arm,
        left_inner,
        center_y,
        colors.primary,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left_inner,
        center_y,
        center_y + downward_tick,
        colors.primary,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        right_inner,
        right_inner + outward_arm,
        center_y,
        colors.primary,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        right_inner,
        center_y,
        center_y + downward_tick,
        colors.primary,
    );
}

/// Project and draw the always-present fixed boresight reference. This is
/// oracle 004afa16, which the cockpit dispatcher invokes earlier in the core
/// pass before the weapon-specific 004b0800 pass. With rockets selected it is
/// the fixed half of the two-piece reticle; the servo-driven I-beam is the moving half.
/// Returns the projected centre (the oracle's `DAT_004aedb4/b8` analog).
pub(crate) fn draw_projected_boresight_reference(
    frame: &mut Frame,
    colors: HudColors,
    input: &HudInput<'_>,
) -> Option<(i32, i32)> {
    // Ground platforms aim with the turret, not the hull: the fixed
    // boresight reference and everything centered on it (the hellfire
    // engagement rectangle) project along the barrel - hull yaw plus
    // turret traverse, physical barrel elevation vertically - so the
    // symbology agrees with the turret-following cameras. Helicopters
    // keep the oracle's exact airframe-attitude boresight.
    let (aim_x, aim_alt, aim_z) =
        if let Some((turret_yaw, barrel_pitch)) = input.ground_turret_servos {
            ground_turret_sight_world_point(
                input.player,
                input.camera_position,
                i64::from(32 * cg_core::flight::CELL_UNITS),
                turret_yaw,
                barrel_pitch,
            )
        } else {
            boresight_world_point(
                input.player,
                input.camera_position,
                i64::from(32 * cg_core::flight::CELL_UNITS),
            )
        };
    let (screen_x, screen_y) = (input.project_world)(aim_x, aim_alt, aim_z)?;
    draw_boresight_reference_shape(frame, colors, screen_x, screen_y);
    Some((screen_x, screen_y))
}

/// Hellfire engagement-rectangle half extents, spec §2.4. `scale` is the
/// oracle optical zoom/projection scalar `DAT_00429882`; `aspect` is the
/// oracle `DAT_004e4258` fixed-point aspect, initialized to 0x10000. Returns
/// `(hx, hy)` where the rectangle spans centre±hx horizontally and ±hy
/// vertically.
pub fn hellfire_engagement_half_extents(scale: i64, screen_width: i32, aspect: i64) -> (i32, i32) {
    if scale <= 0 {
        return (0, 0);
    }
    let quotient = (i128::from(cg_mission::oracle_angle_degrees(46)) << 32) / scale as i128;
    let scaled_width = ((quotient * screen_width as i128) >> 32) as i64;
    let hx = (scaled_width >> 1) as i32;
    let hy = (((scaled_width >> 2) * aspect) as i128 >> 16) as i32;
    (hx, hy)
}

/// Hellfire thick side-bar length, spec §2.4. The oracle comparison and
/// division are unsigned: exact zero produces a zero-length bar through the
/// division, while a negative numerator wraps large and therefore selects
/// full height instead of zero. Values at or above the denominator likewise
/// select full height without dividing.
pub fn hellfire_bar_length(height: i32, numerator: i64, denominator: i64) -> i32 {
    let unsigned_numerator = numerator as u64;
    let unsigned_denominator = denominator as u64;
    if unsigned_numerator >= unsigned_denominator || unsigned_denominator == 0 {
        return height;
    }
    let ratio = ((unsigned_numerator as u128) << 32) / unsigned_denominator as u128;
    ((ratio * height.max(0) as u128) >> 32) as i32
}

/// Hellfire projected engagement symbology, spec §2.4: a dotted rectangle
/// centred on the boresight projection, drawn only when the oracle optical
/// zoom/projection scalar exceeds 0x20b60b40, plus the conditional thick
/// vertical bar at the right edge. The rectangle itself has no target-lock or
/// target-range gate in the oracle bytes; lock state gates only the side bar.
/// `bar` carries `(DAT_00474d80-1, 2*DAT_00484d80)` when the launcher
/// back-link, live type, and target-link gates are satisfied.
pub fn draw_hellfire_engagement(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
    scale: i64,
    range_bar: Option<(i64, i64)>,
) {
    // Unsigned byte comparison: the dotted rectangle requires
    // DAT_00429882 > 0x20b60b40.
    if scale as u64 <= u64::from(cg_mission::oracle_angle_degrees(46)) {
        return;
    }
    let (frame_width, frame_height) = (frame.width, frame.height);
    let (hx, hy) =
        hellfire_engagement_half_extents(scale, frame_width as i32, 1 << 16);
    if hx <= 0 || hy <= 0 {
        return;
    }
    let left = center_x - hx;
    let right = left + 2 * hx;
    let top = center_y - hy;
    let bottom = top + 2 * hy;
    draw_rect_outline_dotted_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        left,
        top,
        right,
        bottom,
        colors.primary,
    );
    if let Some((numerator, denominator)) = range_bar {
        let rect_height = bottom - top;
        let bar_length = hellfire_bar_length(rect_height, numerator, denominator);
        let thickness = if frame_width < 600 { 3 } else { 5 };
        draw_vline_thick_indexed(
            &mut frame.pixels,
            frame_width,
            frame_width,
            frame_height,
            right,
            bottom - bar_length,
            bottom,
            thickness,
            colors.primary,
        );
    }
}

/// Project the oracle's `-distance` longitudinal reference vector through
/// the byte-decoded roll/pitch/yaw rotator and add it to the camera position.
/// The returned tuple is the HUD projector's `(x, alt, z)` ordering; the
/// oracle memory order inside the rotator is `(x,z,y)`.
fn oriented_sight_world_point(
    camera_position: (i64, i64, i64),
    distance: i64,
    pitch: u32,
    yaw: u32,
) -> (i64, i64, i64) {
    let (rotated_x, rotated_z, rotated_y) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -(distance as i32),
        0,
        cg_mission::TransformEntry {
            pitch,
            roll: 0,
            yaw,
        },
    );
    (
        cg_render::object_position32(camera_position.0 + i64::from(rotated_x)),
        camera_position.2 + i64::from(rotated_y),
        cg_render::object_position32(camera_position.1 + i64::from(rotated_z)),
    )
}

/// Fixed boresight reference point, oracle 004afa16. Its orientation input is
/// exactly airframe pitch, airframe yaw, zero roll - no weapon servo. The
/// oracle then translates the `-0x1000000` longitudinal vector by the camera
/// position `DAT_0041be34/38/3c`, not by the aircraft object origin.
pub fn boresight_world_point(
    player: &Object,
    camera_position: (i64, i64, i64),
    distance: i64,
) -> (i64, i64, i64) {
    oriented_sight_world_point(camera_position, distance, player.pitch, player.yaw)
}

/// Rocket steering-cue point, oracle 004b0800 state 1 bytes
/// 004b0a04..004b0a19. The stock oracle orientation input is
/// `DAT_00480d80 + DAT_00476d80` for pitch - airframe pitch plus the live
/// vertical rocket launch-offset servo - exactly airframe yaw for azimuth,
/// and zero roll. Stock has no horizontal convergence channel, so the
/// horizontal lane is always zero there. The enhanced-rocket host channel
/// reuses that same zeroed lane for its small horizontal launch offset;
/// adding it here makes the I-beam show the actual launch attitude while
/// leaving the stock projection unchanged.
pub fn rocket_sight_world_point(
    player: &Object,
    camera_position: (i64, i64, i64),
    distance: i64,
) -> (i64, i64, i64) {
    let pitch = player
        .pitch
        .wrapping_add(player.dynamics.rocket_pitch_offset as u32);
    let yaw = player
        .yaw
        .wrapping_add(player.dynamics.rocket_yaw_offset as u32);
    oriented_sight_world_point(camera_position, distance, pitch, yaw)
}

/// Beam-rider designator point. The moving pipper follows airframe attitude
/// plus the virtual beam servos. It deliberately does not consume any target
/// object position: target magnetism influences only those servo lanes in
/// the simulation.
pub fn beam_sight_world_point(
    player: &Object,
    camera_position: (i64, i64, i64),
    distance: i64,
) -> (i64, i64, i64) {
    let pitch = player
        .pitch
        .wrapping_add(player.dynamics.beam_pitch_offset as u32);
    let yaw = player
        .yaw
        .wrapping_add(player.dynamics.beam_yaw_offset as u32);
    oriented_sight_world_point(camera_position, distance, pitch, yaw)
}

/// Beam-rider snap-aperture angular radius in screen pixels. The aperture
/// represents twice the simulation's raw-boresight half-angle, scaled by the
/// same optical projection scalar relationship as the Hellfire engagement
/// rectangle. Returns `(horizontal_radius, vertical_radius)`.
pub fn beam_snap_aperture_half_extents(scale: i64, screen_width: i32, aspect: i64) -> (i32, i32) {
    if scale <= 0 {
        return (0, 0);
    }
    let quotient = (i128::from(cg_core::BEAM_SNAP_CONE.wrapping_mul(2)) << 32) / scale as i128;
    let scaled_width = ((quotient * screen_width as i128) >> 32) as i64;
    let radius_x = (scaled_width >> 1) as i32;
    let radius_y = (((scaled_width >> 1) * aspect) as i128 >> 16) as i32;
    (radius_x, radius_y)
}

/// Dotted octagonal beam-magnetism aperture centred on the raw boresight
/// projection. Straight horizontal/vertical edges plus forty-five-degree
/// corners keep the cue readable in the HUD's vector style while avoiding a
/// rectangular envelope's oversized diagonal corners.
pub(crate) fn draw_beam_snap_aperture(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
    radius_x: i32,
    radius_y: i32,
) {
    if radius_x < 2 || radius_y < 2 {
        return;
    }
    let (frame_width, frame_height) = (frame.width, frame.height);
    let corner_x = ((radius_x + 1) >> 1).min(radius_x);
    let corner_y = ((radius_y + 1) >> 1).min(radius_y);
    let vertices = [
        (center_x - radius_x + corner_x, center_y - radius_y),
        (center_x + radius_x - corner_x, center_y - radius_y),
        (center_x + radius_x, center_y - radius_y + corner_y),
        (center_x + radius_x, center_y + radius_y - corner_y),
        (center_x + radius_x - corner_x, center_y + radius_y),
        (center_x - radius_x + corner_x, center_y + radius_y),
        (center_x - radius_x, center_y + radius_y - corner_y),
        (center_x - radius_x, center_y - radius_y + corner_y),
    ];
    for edge in 0..vertices.len() {
        let (x0, y0) = vertices[edge];
        let (x1, y1) = vertices[(edge + 1) % vertices.len()];
        draw_line_dotted_indexed(
            &mut frame.pixels,
            frame_width,
            frame_width,
            frame_height,
            x0,
            y0,
            x1,
            y1,
            colors.primary,
        );
    }
}

/// Resolution-scaled beam pipper metrics: `(half_width, height)`. The shape
/// is a downward V whose open lower apex is the exact designator point. The
/// arm slope ratio 6:5 puts each arm at about fifty degrees from horizontal.
pub fn beam_pipper_metrics(screen_width: i32) -> (i32, i32) {
    let half_width = ((screen_width + 64) >> 7) + 2;
    (half_width, (half_width * 6 / 5).max(3))
}

/// Downward-V beam pipper. The two arms stop short of the lower apex so the
/// exact beam point stays visually open. The apex pixel is the tiered
/// magnetism cue: secondary colour while the outer cone only leans the beam
/// in weakly, primary colour once the inner cone snaps the beam onto the
/// target.
pub(crate) fn draw_beam_pipper(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
    assist_active: bool,
    snap_active: bool,
) {
    let (frame_width, frame_height) = (frame.width, frame.height);
    let (half_width, height) = beam_pipper_metrics(frame_width as i32);
    draw_line_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        center_x - half_width,
        center_y - height,
        center_x - 1,
        center_y - 1,
        colors.primary,
    );
    draw_line_indexed(
        &mut frame.pixels,
        frame_width,
        frame_width,
        frame_height,
        center_x + half_width,
        center_y - height,
        center_x + 1,
        center_y - 1,
        colors.primary,
    );
    if assist_active {
        plot_indexed(
            &mut frame.pixels,
            frame_width,
            frame_width,
            frame_height,
            center_x,
            center_y,
            if snap_active { colors.primary } else { colors.secondary },
        );
    }
}

/// Fixed pitch bias magnitude in the cannon sight projection,
/// hud-geometry-spec §2.1. The byte stream subtracts `0xb60b60` (about 1°)
/// in the oracle positive-up/model-forward-negative coordinate convention.
/// There is no range-dependent ballistic term in the sight projector itself;
/// ballistic solutions affect the reticle indirectly by moving the gun servo.
pub const CANNON_SIGHT_PITCH_BIAS: u32 = cg_mission::oracle_angle_degrees(1);

/// Cannon projected aim point, hud-geometry-spec §2.1. The orientation input
/// is airframe pitch plus the actual cannon elevation servo with the fixed
/// sight bias, airframe yaw plus the actual cannon azimuth servo, and zero
/// roll. The longitudinal reference vector uses the same roll/pitch/yaw
/// rotation helper and `(x,z,y)` ordering as the oracle projectile spawn.
pub fn cannon_mount_sight_world_point(
    player: &Object,
    camera_position: (i64, i64, i64),
    distance: i64,
    mount_index: usize,
) -> (i64, i64, i64) {
    let servos = player.dynamics.cannon_servos(mount_index);
    let pitch = player
        .pitch
        .wrapping_add(servos.elevation as u32)
        .wrapping_sub(CANNON_SIGHT_PITCH_BIAS);
    let yaw = player.yaw.wrapping_add(servos.azimuth as u32);
    let (rotated_x, rotated_z, rotated_y) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -(distance as i32),
        0,
        cg_mission::TransformEntry {
            pitch,
            roll: 0,
            yaw,
        },
    );
    (
        cg_render::object_position32(camera_position.0 + i64::from(rotated_x)),
        camera_position.2 + i64::from(rotated_y),
        cg_render::object_position32(camera_position.1 + i64::from(rotated_z)),
    )
}

/// Ground-turret cannon aim point. Same longitudinal reference projection
/// as the helicopter sight, but the orientation is the hull plus the
/// turret servos - the actual barrel direction - with no gunsight bias:
/// the reticle represents where the barrel points.
pub fn ground_turret_sight_world_point(
    player: &Object,
    camera_position: (i64, i64, i64),
    distance: i64,
    turret_yaw: u32,
    turret_pitch: u32,
) -> (i64, i64, i64) {
    // The sightline composes through the hull attitude exactly like the
    // ballistic path: gun elevation innermost, then turret traverse, then
    // hull pitch/roll/yaw. Plain angle addition slews the reticle around
    // the world up axis on sloped ground, divorcing it from both the
    // camera and the strike point.
    let (rotated_x, rotated_z, rotated_y) = cg_mission::rotate_transform_stack(
        0,
        -(distance as i32),
        0,
        &[
            cg_mission::TransformEntry {
                pitch: player.pitch,
                roll: player.roll,
                yaw: player.yaw,
            },
            cg_mission::TransformEntry {
                pitch: 0,
                roll: 0,
                yaw: turret_yaw,
            },
            cg_mission::TransformEntry {
                pitch: turret_pitch,
                roll: 0,
                yaw: 0,
            },
        ],
        3,
    );
    (
        cg_render::object_position32(camera_position.0 + i64::from(rotated_x)),
        camera_position.2 + i64::from(rotated_y),
        cg_render::object_position32(camera_position.1 + i64::from(rotated_z)),
    )
}

/// Weapon-state projected sights, oracle 004b0800. Cannon draws the box with
/// outward ticks and rockets draw the servo-driven I-beam. Hellfires do not
/// project a new point in 004b0800 at all: their dotted engagement rectangle
/// consumes the centre already written by the fixed-boresight pass 004afa16
/// (`DAT_004aedb4/b8`, represented here by `boresight_center`). Stingers are
/// envelope-only and states 4–7 draw nothing.
///
/// The oracle envelope comparisons only maintain `DAT_004aee18` for the TD
/// box. They do not gate these weapon shapes, and target lock is not read by
/// the rocket I-beam path: with no lock the fire-control command returns to
/// zero and the I-beam rejoins the fixed reference as the servo chases home.
pub(crate) fn draw_weapon_sight(
    frame: &mut Frame,
    colors: HudColors,
    input: &HudInput<'_>,
    boresight_center: Option<(i32, i32)>,
) {
    match input.selected_weapon {
        // The coax is a gun slaved to the same turret as the main cannon:
        // same reticle, same sightline.
        cg_core::WeaponSlot::Cannon | cg_core::WeaponSlot::Coax => {
            if let Some((turret_yaw, turret_pitch)) = input.ground_turret_servos {
                let (aim_x, aim_alt, aim_z) = ground_turret_sight_world_point(
                    input.player,
                    input.camera_position,
                    i64::from(32 * cg_core::flight::CELL_UNITS),
                    turret_yaw,
                    turret_pitch,
                );
                if let Some((screen_x, screen_y)) = (input.project_world)(aim_x, aim_alt, aim_z) {
                    draw_ground_cannon_sight(
                        frame,
                        colors,
                        input,
                        screen_x,
                        screen_y,
                        turret_yaw,
                        turret_pitch,
                    );
                }
            } else {
                for (mount_index, visible) in input.cannon_reticle_mounts.iter().copied().enumerate() {
                    if !visible {
                        continue;
                    }
                    let (aim_x, aim_alt, aim_z) =
                        cannon_mount_sight_world_point(
                            input.player,
                            input.camera_position,
                            i64::from(32 * cg_core::flight::CELL_UNITS),
                            mount_index,
                        );
                    if let Some((screen_x, screen_y)) = (input.project_world)(aim_x, aim_alt, aim_z) {
                        draw_cannon_sight(frame, colors, screen_x, screen_y);
                    }
                }
            }
        }
        cg_core::WeaponSlot::Rockets => {
            // Ground vehicles ripple rockets off the turret along the
            // barrel direction - there is no independent rocket servo -
            // so the I-beam projects through the same hull-stacked
            // sightline as the cannon reticle. Helicopters keep the
            // oracle's servo-driven projection.
            let (aim_x, aim_alt, aim_z) = if let Some((x, z, alt)) = input.enhanced_rocket_solution_point {
                (x, alt, z)
            } else if let Some((turret_yaw, turret_pitch)) = input.ground_turret_servos {
                ground_turret_sight_world_point(
                    input.player,
                    input.camera_position,
                    i64::from(32 * cg_core::flight::CELL_UNITS),
                    turret_yaw,
                    turret_pitch,
                )
            } else {
                rocket_sight_world_point(
                    input.player,
                    input.camera_position,
                    i64::from(32 * cg_core::flight::CELL_UNITS),
                )
            };
            if let Some((screen_x, screen_y)) = (input.project_world)(aim_x, aim_alt, aim_z) {
                draw_rocket_ibeam(frame, colors, screen_x, screen_y);
            }
        }
        cg_core::WeaponSlot::Hellfires => {
            if input.player.dynamics.beam_flags & cg_core::helicopter_dynamics::BEAM_FLAG_CAPABLE != 0 {
                if input.player.dynamics.beam_flags & cg_core::helicopter_dynamics::BEAM_FLAG_LOCK != 0 {
                    if let Some((screen_x, screen_y)) = boresight_center {
                        let (radius_x, radius_y) = beam_snap_aperture_half_extents(
                            i64::from(input.optical_zoom_scalar),
                            frame.width as i32,
                            1 << 16,
                        );
                        draw_beam_snap_aperture(
                            frame,
                            colors,
                            screen_x,
                            screen_y,
                            radius_x,
                            radius_y,
                        );
                    }
                }
                let (aim_x, aim_alt, aim_z) = beam_sight_world_point(
                    input.player,
                    input.camera_position,
                    i64::from(32 * cg_core::flight::CELL_UNITS),
                );
                if let Some((screen_x, screen_y)) = (input.project_world)(aim_x, aim_alt, aim_z) {
                    draw_beam_pipper(
                        frame,
                        colors,
                        screen_x,
                        screen_y,
                        input.player.dynamics.beam_flags & cg_core::helicopter_dynamics::BEAM_FLAG_ASSIST != 0,
                        input.player.dynamics.beam_flags & cg_core::helicopter_dynamics::BEAM_FLAG_SNAP != 0,
                    );
                }
            } else if let Some((screen_x, screen_y)) = boresight_center {
                // Oracle bytes at 004b0b51 consume DAT_00429882 directly. That
                // global is the camera optical-zoom/projection scalar written by
                // the zoom keys at 004bfd80/004c0a8b; target distance is not read
                // anywhere in this shape path.
                draw_hellfire_engagement(
                    frame,
                    colors,
                    screen_x,
                    screen_y,
                    i64::from(input.optical_zoom_scalar),
                    input.hellfire_range_bar,
                );
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Weapon-in-priority status block (hud-geometry-spec §5, oracle 004af313)
// ---------------------------------------------------------------------------

/// Oracle `_HMD` weapon-status labels by control-state low bits. Note `TEAM
/// HANDOFF` without a hyphen and `GPS HELLFIRES` plural. Index 7 is the
/// clean-room coaxial machine-gun class: the oracle's own state 7 draws
/// no first line, but that state is unreachable for a real selection -
/// the coax needs the lane and no oracle label exists for it.
pub const WEAPON_STATUS_LABELS: [&str; 8] = [
    "CANNON",
    "ROCKETS",
    "STINGERS",
    "HELLFIRES",
    "ARTILLERY",
    "TEAM HANDOFF",
    "GPS HELLFIRES",
    "COAX",
];

/// Team-link state selection for the `TEAM HANDOFF` state, spec §5.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeamLinkState {
    /// `DAT_0043622d <= 0`
    NotResponding,
    /// `DAT_004a7d80 < 0`
    LinkReady,
    /// otherwise
    LinkActive,
}

impl TeamLinkState {
    pub fn label(self) -> &'static str {
        match self {
            TeamLinkState::NotResponding => "NOT RESPONDING",
            TeamLinkState::LinkReady => "LINK READY",
            TeamLinkState::LinkActive => "LINK ACTIVE",
        }
    }
}

/// Inputs for the weapon-in-priority status block. Values mirror the oracle
/// globals of spec §5; the mission layer owns the wiring because ammunition
/// stores, the stores rail, and the targeting control bits live outside
/// `HudInput` at present.
#[derive(Debug, Clone, Copy)]
pub struct WeaponStatusInput {
    /// Control-byte low three bits: weapon/state 0–7. State 7 draws no
    /// weapon first line.
    pub state: u8,
    /// Raw count value: dword for cannon, byte for missile states.
    pub count: i64,
    /// Stores rail `DAT_00490d80` analog, range `0..0x40000000`.
    pub stores_rail: u32,
    /// Whether the subject airframe has the Comanche's internal weapons
    /// bay. Bayless aircraft carry ordnance externally - always in firing
    /// position - so their counts render primary regardless of the rail.
    pub internal_bay: bool,
    /// `DAT_0043621f` analog: suppresses the Hellfire secondary fallback.
    pub hellfire_count_no_dim: bool,
    /// Beam-riding missile class replaces the stock HELLFIRES label with the
    /// generic ATGM label while retaining the same weapon-slot index.
    pub beam_riding_atgm: bool,
    /// Control byte bit 0x80: target-priority mode.
    pub target_priority: bool,
    /// Control byte bit 0x40: targeting-memory mode (overrides priority).
    pub target_hold: bool,
    /// `DAT_004adb14` valid-count for the TRGT HOLD numeric escape.
    pub target_hold_count: i32,
    /// Team handoff link state for state 5.
    pub link_state: TeamLinkState,
}

/// Decimal width for a weapon state, spec §5.2: cannon dword width 4,
/// missile byte width 2.
pub fn weapon_count_width(state: u8) -> usize {
    if state == 0 {
        4
    } else {
        2
    }
}

/// Count/box colour selection, spec §5.2: the rail comparison is unsigned
/// `>= 0x40000000` for primary. Hellfire states 3 and 6 suppress the
/// secondary fallback when `hellfire_count_no_dim` is set. A bayless
/// airframe's externally-mounted stores are always in firing position,
/// so they render primary at any rail position.
pub fn weapon_count_uses_primary(input: &WeaponStatusInput) -> bool {
    let rail_open = !input.internal_bay || input.stores_rail >= (1 << 30);
    match input.state {
        0 | 4 => true,
        1 | 2 => rail_open,
        3 | 6 => input.hellfire_count_no_dim || rail_open,
        _ => true,
    }
}

/// Weapon-in-priority status block, oracle 004af313. FONTMGR is seeded
/// centred at `(width*3)>>5` with pen row `height - font_metric -
/// (height>>2)` - the input row is the glyph-cell top, not a baseline.
/// Each rendered line is a separate centred string that consumes one
/// `line_advance` (`cell+1`) of pen state. The layout is therefore three
/// stacked centred lines, not label+count on one line:
///
///   * cell `y0`: the weapon label in primary;
///   * cell `y0 + cell+1`: the fixed-width leading-space count, centred on
///     its own and boxed per spec §5.3 in the rail-selected colour
///     (`TEAM HANDOFF` draws the link-state line here instead, then the
///     pen is pulled back one advance per spec §5.4);
///   * cell `pen + 2*cell`: the target-mode string - `TRGT HOLD`
///     overrides `TRGT PRIORITY` overrides `TRGT CYCLE`.
pub fn draw_weapon_status_block(
    frame: &mut Frame,
    font: &FntFont,
    colors: HudColors,
    input: &WeaponStatusInput,
) {
    let cell_height_px = i32::from(font.cell_height);
    let center_x = ((frame.width as i32) * 3) >> 5;
    // The oracle's input row is the FONTMGR pen row = glyph-cell top.
    let mut cell_top_y = frame.height as i32 - cell_height_px - (frame.height as i32 >> 2);
    // The oracle masks its control byte to three bits and treats state 7
    // as its no-weapon encoding. This lane carries the weapon-slot index
    // directly, where 7 is the clean-room coax class - a real selectable
    // weapon - so neither the mask nor the suppression applies.
    let state = input.state;

    if (state as usize) < WEAPON_STATUS_LABELS.len() {
        let label = if state == cg_core::WeaponSlot::Hellfires.index() as u8 && input.beam_riding_atgm {
            "ATGM"
        } else {
            WEAPON_STATUS_LABELS[state as usize]
        };
        let text_x = centered_start_x(font, center_x, label);
        let _ = draw_text(frame, font, text_x, cell_top_y, label, colors.primary);
        cell_top_y += font.line_advance();
        if state == 5 {
            // TEAM HANDOFF: link-state text on the second centred line,
            // then the pen is pulled back one advance so the target-mode
            // line lands at the same cell as the two-line weapon states.
            let link = input.link_state.label();
            let link_x = centered_start_x(font, center_x, link);
            let _ = draw_text(frame, font, link_x, cell_top_y, link, colors.primary);
            cell_top_y -= font.line_advance();
        } else {
            // Count on its own centred line, boxed per spec §5.3:
            // `[start-gap-1, cell-1, cursor, cell+metric]`. The oracle's
            // per-class widths assume its own store sizes; the roster's
            // volume fits (a 192-round rocket truck) outgrow the missile
            // byte width, so the field widens to the value's digit count
            // rather than truncating the significant digits away.
            let width = weapon_count_width(state)
                .max(input.count.unsigned_abs().to_string().len());
            let count_text = format_oracle_count(input.count, width);
            let count_pen = if weapon_count_uses_primary(input) {
                colors.primary
            } else {
                colors.secondary
            };
            numeric_readout(
                frame,
                font,
                center_x,
                cell_top_y + i32::from(font.baseline_offset),
                &count_text,
                count_pen,
            );
        }
    }

    // Target-mode line, spec §5.5: the routine adds 2*font_metric to the
    // pen row carried through the weapon block; bit 0x40 (HOLD) has
    // priority over bit 0x80 (PRIORITY).
    cell_top_y += 2 * cell_height_px;
    let mode_line = if input.target_hold {
        format!("TRGT HOLD {}", input.target_hold_count)
    } else if input.target_priority {
        "TRGT PRIORITY".to_string()
    } else {
        "TRGT CYCLE".to_string()
    };
    let mode_x = centered_start_x(font, center_x, &mode_line);
    let _ = draw_text(frame, font, mode_x, cell_top_y, &mode_line, colors.primary);
}
