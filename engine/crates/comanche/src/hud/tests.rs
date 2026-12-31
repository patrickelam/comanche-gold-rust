use super::compass::compass_waypoint_glyph;
use super::radar::{
    radar_blip_colors, radar_blip_shape, radar_scope_aspect_q16, radar_scope_geometry,
    RADAR_WORLD_SPAN,
};
use super::systems::{
    draw_rocket_burst_status, mission_message_origin, targets_remaining_line,
    targets_remaining_origin,
};
use super::targeting::{clip_td_box, td_box_half_sizes, td_box_margin_halves};
use super::weapons::{
    beam_pipper_metrics, beam_sight_world_point, beam_snap_aperture_half_extents,
    boresight_reference_metrics, boresight_world_point, cannon_mount_sight_world_point,
    draw_beam_pipper, draw_beam_snap_aperture, draw_boresight_reference_shape, draw_cannon_sight,
    draw_hellfire_engagement, draw_rocket_ibeam, ground_drop_angle_for_yards,
    hellfire_bar_length, hellfire_engagement_half_extents, rocket_sight_world_point,
    weapon_count_uses_primary,
    weapon_count_width, CANNON_SIGHT_PITCH_BIAS,
};
use super::*;

fn test_player() -> Object {
    Object {
        generation: 1,
        alive: true,
        behavior: cg_core::object::Behavior::Helicopter,
        unit: None,
        x: 0,
        z: 0,
        alt: 100 * 87_381,
        flags: 0x10,
        damage: 0,
        hull: 500,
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

#[test]
fn font_tiers_match_oracle_thresholds() {
    assert_eq!(font_tier_for_width(320), 0);
    assert_eq!(font_tier_for_width(399), 0);
    assert_eq!(font_tier_for_width(400), 1);
    assert_eq!(font_tier_for_width(639), 1);
    assert_eq!(font_tier_for_width(640), 2);
    assert_eq!(font_tier_for_width(799), 2);
    assert_eq!(font_tier_for_width(800), 3);
}

fn hud_projection_for_test(pitch8: i32) -> OracleHudProjection {
    OracleHudProjection {
        camera_x: 0,
        camera_y: 0,
        camera_z: 0,
        yaw: 0,
        frame_width: 640,
        // Odd oracle viewport height 373: exact center is 186.5 rows.
        level_center_y8: 373 * 128,
        kx: 0x14142,
        ky: -81919,
        pitch_displacement8: pitch8,
        roll_shear_a: 0,
        roll_shear_b: 0,
    }
}

#[test]
fn hud_projection_adds_object_pitch_displacement_in_8_8_rows() {
    let ahead_z = -(20i64 << 19);
    let level = hud_projection_for_test(0).project(0, 0, ahead_z).unwrap();
    assert_eq!((level.0, level.1), (320, 186));

    // Controlled oracle capture at +22.5°: DAT_00429936=0x848b. The
    // oracle adds center and displacement before the final 8.8 truncation,
    // so the odd viewport's half-row carries into the integer result:
    // floor(186.5 + 0x848b/256)=319.
    let pitched = hud_projection_for_test(0x848b)
        .project(0, 0, ahead_z)
        .unwrap();
    assert_eq!((pitched.0, pitched.1), (320, 319));

    // A half-row displacement exactly complements the odd-height center's
    // half row; truncating the center too early would incorrectly keep
    // the result at row 186.
    let half = hud_projection_for_test(0x80)
        .project(0, 0, ahead_z)
        .unwrap();
    assert_eq!(half.1, 187);
}

#[test]
fn hud_projection_yaw_zero_orientation_and_near_plane_match_oracle() {
    let projection = hud_projection_for_test(0);
    let ahead_z = -(20i64 << 19);
    let right = projection.project(2i64 << 19, 0, ahead_z).unwrap();
    assert!(
        right.0 > 320,
        "positive target x projects right at yaw zero: {right:?}"
    );
    let high = projection.project(0, 2i64 << 19, ahead_z).unwrap();
    assert!(
        high.1 < 186,
        "positive target altitude projects upward through negative KY: {high:?}"
    );
    assert!(
        projection.project(0, 0, 20i64 << 19).is_none(),
        "positive z is behind the yaw-zero camera"
    );
    assert!(
        projection.project(0, 0, -0x43000).is_none(),
        "depth below 0x44000 is clipped"
    );
}

#[test]
fn hud_projection_matches_control_capture_input_output_dwords() {
    // Live oracle capture: input target triple at 0042ca60/64/68 and
    // camera triple/yaw at 0041be34..4c produced lateral/depth/vertical
    // ffc071a4/06469644/ff6cd10d and final 8.8 screen coordinates
    // 000143ed/0000ee6d. The coefficients below are the same capture's
    // DAT_00424454/58, DAT_00429936/3a/46, and center dwords.
    let projection = OracleHudProjection {
        camera_x: -1261844442,
        camera_y: 15285299,
        camera_z: 1832877315,
        yaw: 0x5b10_cc59,
        frame_width: 640,
        level_center_y8: 0xba00,
        kx: 0x14a06,
        ky: -0x1377e,
        pitch_displacement8: 0x15c7,
        roll_shear_a: -86920256,  // 0xfad1b3c0
        roll_shear_b: -173850624, // 0xf5a34000
    };
    let projected = projection
        .project(-1342177280, 5639488, 1901068288)
        .expect("captured point is beyond the oracle near plane");
    assert_eq!(projected, (0x143, 0xee, 0x0646_9644));
}

fn spacing_test_font() -> FntFont {
    let mut data = vec![0u8; 8 + 256 * 4];
    data[0..4].copy_from_slice(b"FNT1");
    data[4] = 1;
    data[5] = 7;
    data[6] = 1;
    data[7] = 3;
    let offset = data.len() as u32;
    for char_code in [b'A', b'B'] {
        let glyph_offset = 8 + char_code as usize * 4;
        data[glyph_offset..glyph_offset + 4]
            .copy_from_slice(&((offset << 8) | 3).to_le_bytes());
    }
    // Width-three blank glyphs: no bitmap rows, so measurement is exactly
    // directory width three plus one horizontal-spacing pixel per byte.
    data.extend_from_slice(&[0, 0]);
    parse_fnt(&data).unwrap()
}

fn target_line_test_font() -> FntFont {
    let mut data = vec![0u8; 8 + 256 * 4];
    data[0..4].copy_from_slice(b"FNT1");
    data[4] = 1;
    data[5] = 7;
    data[6] = 1;
    data[7] = 3;
    let offset = data.len() as u32;
    for char_code in b"ABCDEFGHIJKLMNOPQRSTUVWXYZ 0123456789:".iter().copied() {
        let glyph_offset = 8 + char_code as usize * 4;
        data[glyph_offset..glyph_offset + 4]
            .copy_from_slice(&((offset << 8) | 3).to_le_bytes());
    }
    // Width-three, one-row solid glyphs: measurement is exact while the
    // drawing test can prove pen and cell-top placement.
    data.extend_from_slice(&[0, 1, 0x07]);
    parse_fnt(&data).unwrap()
}

#[test]
fn targets_remaining_line_format_and_origin_match_oracle_status_cluster() {
    assert_eq!(targets_remaining_line(4), "TARGETS 4");
    // 00413f13 performs unsigned dword conversion; negative internal
    // values are displayed through their u32 bit pattern.
    assert_eq!(targets_remaining_line(-1), "TARGETS 4294967295");

    let font = target_line_test_font();
    let line = targets_remaining_line(4);
    // Nine width-three glyphs plus one spacing pixel per byte measure 36;
    // oracle layout subtracts the trailing spacing count for width 35.
    // At 640x480 center x is 7/8*640=560, so x=560-(35>>1)=543.
    // y starts at 480-2*7-(480>>2)=346 and drops three CR-terminated
    // status lines by 3*(7+1), giving cell-top row 370.
    assert_eq!(targets_remaining_origin(640, 480, &font, &line), (543, 370));
}

#[test]
fn targets_remaining_draws_at_oracle_cell_top_in_primary_pen() {
    let font = target_line_test_font();
    let mut frame = Frame::new(640, 480);
    let colors = HudColors {
        primary: 42,
        secondary: 43,
        warning: 44,
        warning_dim: 46,
        inset: 45,
    };
    draw_targets_remaining_status(
        &mut frame,
        &font,
        colors,
        4,
        // Rails low and damage above the `GEAR UP` gate suppress the
        // advisory lines, leaving only the TARGETS row under test.
        StatusLineInput {
            bay_rail: 0,
            gear_rail: 0,
            gear_damage: 0x17fffa,
            horizontal_speed: 0,
        },
        None,
    );
    let (x, y) = targets_remaining_origin(640, 480, &font, &targets_remaining_line(4));
    let pixel_at = |px: i32, py: i32| frame.pixels[py as usize * frame.width + px as usize];
    assert_eq!(pixel_at(x, y), 42);
    assert_eq!(pixel_at(x + 2, y), 42);
    assert_eq!(pixel_at(x, y - 1), 0, "y is the cell top, not a baseline");
    assert_eq!(
        pixel_at(x, y + 1),
        0,
        "the one-row synthetic glyph occupies only the top row"
    );
}

#[test]
fn rocket_burst_status_draws_in_the_vacant_malfunction_row() {
    let font = target_line_test_font();
    let mut frame = Frame::new(640, 480);
    let colors = HudColors {
        primary: 42,
        secondary: 43,
        warning: 44,
        warning_dim: 46,
        inset: 45,
    };
    draw_rocket_burst_status(&mut frame, &font, colors, "ROCKETS: 2X");
    // Eleven width-three glyphs plus one spacing pixel per byte measure 44;
    // layout subtracts the trailing spacing count for width 43. Center x is
    // 7/8*640=560, so x=560-(43>>1)=539. The row is the status cluster's
    // first cell top: 480-2*7-(480>>2)=346, the vacant MALFUNCTION slot.
    let pixel_at = |px: i32, py: i32| frame.pixels[py as usize * frame.width + px as usize];
    assert_eq!(pixel_at(539, 346), 42);
    assert_eq!(pixel_at(539, 345), 0, "y is the cell top, not a baseline");
    let row_has_pen = |row: i32| {
        (0..frame.width as i32).any(|x| frame.pixels[row as usize * frame.width + x as usize] == 42)
    };
    assert!(!row_has_pen(354), "the BAY row is not touched");
    assert!(!row_has_pen(362), "the GEAR row is not touched");
    assert!(!row_has_pen(370), "the TARGETS row is not touched");
}

#[test]
fn melee_score_replaces_targets_with_kills_and_deaths_rows() {
    let font = target_line_test_font();
    let mut frame = Frame::new(640, 480);
    let colors = HudColors {
        primary: 42,
        secondary: 43,
        warning: 44,
        warning_dim: 46,
        inset: 45,
    };
    draw_targets_remaining_status(
        &mut frame,
        &font,
        colors,
        4,
        StatusLineInput {
            bay_rail: 0,
            gear_rail: 0,
            gear_damage: 0x17fffa,
            horizontal_speed: 0,
        },
        Some((2, 3)),
    );
    // initial_y is 346 at 640x480 with the seven-cell test font, advance 8:
    // KILLS occupies the fourth status slot (row 370) and DEATHS one
    // further advance lower (row 378), with the empty advisory rows silent.
    let row_has_pen = |row: i32| {
        (0..frame.width as i32).any(|x| frame.pixels[row as usize * frame.width + x as usize] == 42)
    };
    assert!(!row_has_pen(346), "no MALFUNCTION line is emitted");
    assert!(!row_has_pen(354), "bay rail low suppresses BAY");
    assert!(!row_has_pen(362), "gear gates suppress GEAR/GEAR UP");
    assert!(row_has_pen(370), "KILLS occupies the TARGETS slot");
    assert!(row_has_pen(378), "DEATHS is one line advance below KILLS");
    assert!(!row_has_pen(386), "no further status rows are emitted");

    // The same call without a melee score must not emit the DEATHS row.
    let mut sp_frame = Frame::new(640, 480);
    draw_targets_remaining_status(
        &mut sp_frame,
        &font,
        colors,
        4,
        StatusLineInput {
            bay_rail: 0,
            gear_rail: 0,
            gear_damage: 0x17fffa,
            horizontal_speed: 0,
        },
        None,
    );
    assert!(
        !(0..sp_frame.width as i32)
            .any(|x| sp_frame.pixels[378 * sp_frame.width + x as usize] == 42),
        "the TARGETS branch ends at the fourth status slot"
    );
}

#[test]
fn mission_message_origin_is_bottom_line_centered_in_oracle_order() {
    let font = spacing_test_font();
    // Two width-3 glyphs plus one spacing pixel each produce cursor
    // advance 8, but the oracle layout width subtracts the trailing
    // spacing count and is therefore 7. Centering uses oracle order
    // `(frame_width>>1)-(layout_width>>1)`, so x=317. The synthetic cell
    // height seven puts the first glyph-cell row at 480-7-2=471.
    assert_eq!(mission_message_origin(640, 480, &font, "AB"), (317, 471));
}

#[test]
fn compass_waypoint_marker_uses_custom_low_font_glyphs() {
    assert_eq!(compass_waypoint_glyph(0, 45), 0x1a);
    assert_eq!(compass_waypoint_glyph(44, 45), 0x1a);
    assert_eq!(compass_waypoint_glyph(-44, 45), 0x1a);
    assert_eq!(
        compass_waypoint_glyph(45, 45),
        0x1a,
        "oracle edge equality remains on-scale"
    );
    assert_eq!(
        compass_waypoint_glyph(-45, 45),
        0x1a,
        "oracle edge equality remains on-scale"
    );
    assert_eq!(compass_waypoint_glyph(46, 45), 0x1c);
    assert_eq!(compass_waypoint_glyph(-46, 45), 0x1d);
    // Control-range font bytes below 0x80 are single UTF-8 bytes, so the
    // byte-oriented FNT1 renderer receives the oracle glyph code itself
    // rather than an ASCII substitute or multi-byte escape sequence.
    assert_eq!(font_glyph_string(0x1a, String::new()).as_bytes(), &[0x1a]);
    assert_eq!(font_glyph_string(0x1c, String::new()).as_bytes(), &[0x1c]);
    assert_eq!(font_glyph_string(0x1d, String::new()).as_bytes(), &[0x1d]);
}

#[test]
fn torque_neutral_collective_full_rotor_is_about_70() {
    assert_eq!(oracle_torque_metric(0x80, 0x4000_0000), 70);
    assert!(oracle_torque_metric(0xcc, 0x4000_0000) <= 100);
}

#[test]
fn groundspeed_uses_octant_approximation() {
    // major=0x1000, minor=0x800 => magnitude 0x1190 before scaling.
    let expected = (((0x1000i128 + ((0x800i128 * 5) >> 4)) * 0x3557dfi128) >> 32) as i32;
    assert_eq!(oracle_groundspeed(0x1000, 0x800), expected);
    assert_eq!(oracle_groundspeed(-0x1000, 0x800), expected);
}

#[test]
fn rate_conversion_uses_feet_and_60hz_ticks() {
    assert_eq!(rate_of_climb_fpm(0x15555), 3600);
}

#[test]
fn td_box_half_sizes_at_640_pitch_are_ten() {
    assert_eq!(td_box_half_sizes(640, 640), (10, 10));
    assert_eq!(td_box_half_sizes(320, 320), (5, 5));
}

#[test]
fn td_box_margin_halves_are_half_the_nominal() {
    assert_eq!(td_box_margin_halves(640, 640), (5, 5));
}

#[test]
fn td_box_clip_preserves_size_then_shrinks() {
    // Box centred off the left edge: half-size 10 box at x=-15..5.
    // The left edge clamps to 0 and the right edge shifts by +15.
    let (l, t, r, b) = clip_td_box(-15, 100, 5, 120, 0, 0, 639, 479, 5, 5);
    assert_eq!(l, 0 + 5, "clipped then shrunk inward by half margin");
    assert_eq!(r, 20 - 5);
    // The inward shrink applies on every side once any clipping occurred,
    // including the sides that did not violate the clip.
    assert_eq!(t, 105);
    assert_eq!(b, 115);
}

#[test]
fn td_box_unclipped_is_not_shrunk() {
    let (l, t, r, b) = clip_td_box(100, 100, 120, 120, 0, 0, 639, 479, 5, 5);
    assert_eq!((l, t, r, b), (100, 100, 120, 120));
}

#[test]
fn corner_bracket_arms_are_quarter_length() {
    let mut pixels = vec![0u8; 41 * 41];
    // Box 0..40 inclusive: W=H=40, quarter arms of length 10.
    cg_render::draw2d::draw_rect_corner_brackets_indexed(
        &mut pixels, 41, 41, 41, 0, 0, 40, 40, 9,
    );
    // Top edge: x 0..=10 and 30..=40 drawn, gap at x 11..29.
    assert_eq!(pixels[0], 9);
    assert_eq!(pixels[10], 9);
    assert_eq!(pixels[11], 0);
    assert_eq!(pixels[29], 0);
    assert_eq!(pixels[30], 9);
    assert_eq!(pixels[40], 9);
    // Left edge: y 0..=10 and 30..=40 drawn.
    assert_eq!(pixels[10 * 41], 9);
    assert_eq!(pixels[11 * 41], 0);
    assert_eq!(pixels[30 * 41], 9);
    // Bottom-right corner arms.
    assert_eq!(pixels[40 * 41 + 40], 9);
    assert_eq!(pixels[40 * 41 + 30], 9);
    assert_eq!(pixels[40 * 41 + 29], 0);
}

#[test]
fn oracle_count_formatting_is_fixed_width_leading_space() {
    assert_eq!(format_oracle_count(500, 4), " 500");
    assert_eq!(format_oracle_count(38, 2), "38");
    assert_eq!(format_oracle_count(4, 2), " 4");
    assert_eq!(format_oracle_count(0, 2), " 0");
    assert_eq!(format_oracle_count(0, 4), "   0");
    // More digits than the width: least-significant digits fit.
    assert_eq!(format_oracle_count(12345, 4), "2345");
    assert_eq!(format_oracle_count(123, 2), "23");
}

#[test]
fn weapon_count_width_matches_oracle() {
    assert_eq!(weapon_count_width(0), 4);
    assert_eq!(weapon_count_width(1), 2);
    assert_eq!(weapon_count_width(6), 2);
}

#[test]
fn stores_rail_threshold_is_unsigned_40000000() {
    let base = WeaponStatusInput {
        state: 1,
        count: 38,
        stores_rail: 0x4000_0000,
        internal_bay: true,
        hellfire_count_no_dim: false,
        beam_riding_atgm: false,
        target_priority: false,
        target_hold: false,
        target_hold_count: 0,
        link_state: TeamLinkState::LinkReady,
    };
    assert!(weapon_count_uses_primary(&base));
    // A bayless airframe's external stores are always in firing position:
    // primary at any rail position, including the never-animated zero.
    let bayless = WeaponStatusInput {
        internal_bay: false,
        stores_rail: 0,
        ..base
    };
    assert!(weapon_count_uses_primary(&bayless));
    let bayless_hellfire = WeaponStatusInput {
        state: 3,
        internal_bay: false,
        stores_rail: 0,
        hellfire_count_no_dim: false,
        ..base
    };
    assert!(weapon_count_uses_primary(&bayless_hellfire));
    let low = WeaponStatusInput {
        stores_rail: 0x3fff_ffff,
        ..base
    };
    assert!(!weapon_count_uses_primary(&low));
    // Cannon and artillery are always primary.
    assert!(weapon_count_uses_primary(&WeaponStatusInput {
        state: 0,
        stores_rail: 0,
        ..base
    }));
    assert!(weapon_count_uses_primary(&WeaponStatusInput {
        state: 4,
        stores_rail: 0,
        ..base
    }));
    // Hellfire secondary fallback suppressed by the no-dim flag.
    let hf = WeaponStatusInput {
        state: 3,
        stores_rail: 0,
        hellfire_count_no_dim: true,
        ..base
    };
    assert!(weapon_count_uses_primary(&hf));
    let hf_dim = WeaponStatusInput {
        state: 3,
        stores_rail: 0,
        ..base
    };
    assert!(!weapon_count_uses_primary(&hf_dim));
}

#[test]
fn hellfire_engagement_extents_ratio_math() {
    // scale == gate: q is exactly 1.0 and S is the width. The draw gate
    // itself is strict, so this boundary is useful only for ratio math.
    let (half_width, half_height) =
        hellfire_engagement_half_extents(0x20b6_0b40, 640, 0x1_0000);
    assert_eq!(half_width, 320);
    assert_eq!(half_height, 160);
    // Double the scale halves the extents.
    let (half_width_double_scale, half_height_double_scale) =
        hellfire_engagement_half_extents(0x20b6_0b40 * 2, 640, 0x1_0000);
    assert_eq!(half_width_double_scale, 160);
    assert_eq!(half_height_double_scale, 80);
}

#[test]
fn hellfire_engagement_extents_match_oracle_zoom_scalars() {
    // Oracle default DAT_00429882 = 0x40000000. Integer sequence:
    // q=0x82d82d00, S=327 at width 640, hx=S>>1, hy=S>>2.
    assert_eq!(
        hellfire_engagement_half_extents(0x4000_0000, 640, 0x1_0000),
        (163, 81)
    );
    assert_eq!(
        hellfire_engagement_half_extents(0x4000_0000, 320, 0x1_0000),
        (81, 40)
    );
    // Widest byte-decoded zoom scalar: q=0xc4444444, S=490 at width 640.
    assert_eq!(
        hellfire_engagement_half_extents(0x2aaa_aa80, 640, 0x1_0000),
        (245, 122)
    );
    // The old placeholder passed gate+1 and spanned nearly the full width.
    assert_eq!(
        hellfire_engagement_half_extents(0x20b6_0b41, 640, 0x1_0000),
        (319, 159)
    );
}

#[test]
fn hellfire_engagement_draw_gate_is_strict_oracle_threshold() {
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let mut frame = Frame::new(640, 480);
    draw_hellfire_engagement(&mut frame, colors, 320, 240, 0x20b6_0b40, None);
    assert!(
        !frame.pixels.iter().any(|&pixel| pixel == 11),
        "equality with the unsigned gate draws nothing"
    );

    let mut frame = Frame::new(640, 480);
    draw_hellfire_engagement(&mut frame, colors, 320, 240, 0x4000_0000, None);
    assert!(
        frame.pixels.iter().any(|&pixel| pixel == 11),
        "the default optical scalar draws the dotted rectangle"
    );
}

#[test]
fn beam_snap_aperture_scales_with_optical_angle() {
    // The default 90-degree scalar maps the ten-degree total aperture width
    // to seventy pixels at 640 wide, or a thirty-five-pixel radius.
    assert_eq!(
        beam_snap_aperture_half_extents(0x4000_0000, 640, 0x1_0000),
        (35, 35)
    );
    assert_eq!(
        beam_snap_aperture_half_extents(0x4000_0000, 320, 0x1_0000),
        (17, 17)
    );
    assert_eq!(beam_snap_aperture_half_extents(0, 640, 0x1_0000), (0, 0));
}

#[test]
fn beam_snap_aperture_is_a_dotted_octagon() {
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let mut frame = Frame::new(320, 200);
    draw_beam_snap_aperture(&mut frame, colors, 160, 100, 8, 8);
    // Radius eight gives horizontal/vertical sides plus diagonal corners.
    // Each edge uses the shared four-on/four-off dotted cadence.
    assert_eq!(frame.pixels[92 * 320 + 156], 11);
    assert_eq!(frame.pixels[92 * 320 + 159], 11);
    assert_eq!(frame.pixels[92 * 320 + 160], 0);
    assert_eq!(frame.pixels[92 * 320 + 164], 11);
    assert_eq!(frame.pixels[96 * 320 + 168], 11);
}

#[test]
fn beam_pipper_leaves_open_apex_until_assist_is_active() {
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    assert_eq!(beam_pipper_metrics(320), (5, 6));
    let mut frame = Frame::new(320, 200);
    draw_beam_pipper(&mut frame, colors, 160, 100, false, false);
    assert_eq!(frame.pixels[94 * 320 + 155], 11);
    assert_eq!(frame.pixels[94 * 320 + 165], 11);
    assert_eq!(frame.pixels[100 * 320 + 160], 0, "manual beam apex remains open");
    draw_beam_pipper(&mut frame, colors, 160, 100, true, false);
    assert_eq!(
        frame.pixels[100 * 320 + 160],
        12,
        "outer-cone magnetism plots the apex pixel in the secondary colour"
    );
    draw_beam_pipper(&mut frame, colors, 160, 100, true, true);
    assert_eq!(
        frame.pixels[100 * 320 + 160],
        11,
        "the inner snap cone plots the apex pixel in the primary colour"
    );
}

#[test]
fn beam_sight_uses_virtual_designator_servos() {
    let mut player = test_player();
    player.dynamics.beam_pitch_offset = 0x0100_0000;
    player.dynamics.beam_yaw_offset = 0x0100_0000;
    player.dynamics.rocket_pitch_offset = -0x0100_0000;
    player.dynamics.rocket_yaw_offset = -0x0100_0000;
    let (x, alt, z) = beam_sight_world_point(
        &player,
        (player.x, player.z, player.alt),
        0x1000_0000,
    );
    assert!(x < 0, "positive beam yaw projects left in oracle angle convention: {x:x}");
    assert!(alt > player.alt, "positive beam pitch raises the designator point: {alt:x}");
    assert!(z < -0xf0_0000, "the designator remains forward at small offsets: {z:x}");
}

#[test]
fn hellfire_bar_length_ratio() {
    assert_eq!(hellfire_bar_length(100, 1, 2), 50);
    assert_eq!(
        hellfire_bar_length(100, 2, 2),
        100,
        "numerator >= denominator gives full height"
    );
    assert_eq!(hellfire_bar_length(100, 1, 4), 25);
    assert_eq!(
        hellfire_bar_length(100, 0, 4),
        0,
        "exact zero reaches the unsigned division and produces zero"
    );
    assert_eq!(
        hellfire_bar_length(100, -1, 4),
        100,
        "negative numerators wrap large in the oracle unsigned branch"
    );
}

#[test]
fn cannon_envelope_byte_comparisons() {
    assert!(cannon_in_envelope(0, 0, 0, 0));
    // Strict bounds: equality with the bound rejects.
    assert!(!cannon_in_envelope(0x0e38_e380, 0, 0, 0));
    assert!(!cannon_in_envelope(-0x1fff_ffe0, 0, 0, 0));
    // Inclusive difference bounds.
    assert!(cannon_in_envelope(0x5b_05b0, 0, 0, 0));
    assert!(!cannon_in_envelope(0x5b_05b1, 0, 0, 0));
}

#[test]
fn hud_color_mode_cycle_wraps_above_three() {
    let mut mode = HudColorMode::default();
    assert_eq!(mode.mode, 0);
    assert_eq!(mode.rgb(), ([0xff, 0xff, 0xff], [0xa1, 0xa1, 0xa1]));
    mode.cycle();
    assert_eq!(mode.mode, 1);
    assert_eq!(mode.rgb(), ([0x33, 0xff, 0x33], [0x1d, 0x92, 0x1d]));
    mode.cycle();
    assert_eq!(mode.mode, 2);
    assert_eq!(mode.rgb(), ([0xfa, 0xf0, 0x3f], [0xe6, 0xd7, 0x14]));
    mode.cycle();
    assert_eq!(mode.mode, 3);
    assert_eq!(
        mode.rgb(),
        ([0, 0, 0], [0, 0, 0]),
        "mode 3 is the distinct zero-entry state"
    );
    assert_eq!(mode.table_indices(), None);
    mode.cycle();
    assert_eq!(mode.mode, 0);
}

#[test]
fn hud_vector_pass_renders_without_fonts_or_panicking() {
    let player = Object {
        generation: 1,
        alive: true,
        behavior: cg_core::object::Behavior::Helicopter,
        unit: None,
        x: 0,
        z: 0,
        alt: 100 * 87_381,
        flags: 0x10,
        damage: 0,
        hull: 500,
        age: 0,
        vx: 0x1000,
        vz: 0x2000,
        vy: 0x1000,
        pitch: 0,
        yaw: 0,
        roll: 0,
        rotor: 0,
        blast_radius: 0,
        dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
    };
    let fonts = HudFonts {
        hud8: None,
        hud12: None,
        hud16: None,
        hud24: None,
        hud32: None,
    };
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let project = |_: i64, _: i64, _: i64| Some((160, 120));
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: Some(WaypointSymbol {
            index: 1,
            x: 0,
            z: 1000,
            alt: 0,
        }),
        next_next_waypoint: Some(WaypointSymbol {
            index: 2,
            x: 0,
            z: 2000,
            alt: 0,
        }),
        target: None,
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Rockets,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);
    render_oracle_hud(&mut frame, &fonts, colors, &input);
    assert!(frame.pixels.iter().any(|&pixel| pixel == 11));

    // Detail state zero gates the entire oracle HUD cascade before even
    // the common weapon/waypoint passes run.
    let hidden = HudInput { detail: 0, ..input };
    let mut frame = Frame::new(320, 200);
    render_oracle_hud(&mut frame, &fonts, colors, &hidden);
    assert!(frame.pixels.iter().all(|&pixel| pixel == 0));
}

#[test]
fn altitude_target_caret_uses_lock_state_color_and_center_row() {
    let mut player = test_player();
    player.dynamics.agl = 100 * 87_381;
    player.dynamics.external_altitude_target = player.dynamics.agl;
    let font = target_line_test_font();
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let project = |_: i64, _: i64, _: i64| None;
    let make_input = |altitude_lock_active| HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None,
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: false,
        target_in_envelope: false,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Cannon,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let render = |active, width, height| {
        let mut frame = Frame::new(width, height);
        super::engine::draw_vertical_scale(&mut frame, Some(&font), colors, &make_input(active));
        frame
    };
    let pixel = |frame: &Frame, x: i32, y: i32| {
        frame.pixels[y as usize * frame.width + x as usize]
    };

    let active = render(true, 320, 200);
    for x in 46..=49 {
        assert_eq!(pixel(&active, x, 103), 13, "active centre row x{x}");
    }
    assert_eq!(pixel(&active, 45, 101), 13);
    assert_eq!(pixel(&active, 46, 101), 13);
    assert_eq!(pixel(&active, 45, 105), 13);
    assert_eq!(pixel(&active, 46, 105), 13);

    let inactive = render(false, 320, 200);
    for x in 46..=49 {
        assert_eq!(pixel(&inactive, x, 102), 15, "inactive upper body x{x}");
        assert_eq!(pixel(&inactive, x, 103), 0, "inactive centre row stays open x{x}");
    }
    assert_eq!(pixel(&inactive, 45, 101), 15);
    assert_eq!(pixel(&inactive, 46, 101), 15);
    assert_eq!(pixel(&inactive, 45, 105), 15);
    assert_eq!(pixel(&inactive, 46, 105), 15);

    let active_large = render(true, 640, 480);
    for x in 82..=89 {
        assert_eq!(pixel(&active_large, x, 243), 13, "large active centre row x{x}");
    }
    for (x, y) in [(82, 240), (83, 240), (82, 246), (83, 246)] {
        assert_eq!(pixel(&active_large, x, y), 13, "large active short row ({x},{y})");
    }

    let inactive_large = render(false, 640, 480);
    for x in 82..=89 {
        assert_eq!(pixel(&inactive_large, x, 242), 15, "large inactive upper body x{x}");
        assert_eq!(pixel(&inactive_large, x, 243), 0, "large inactive centre row stays open x{x}");
    }
    for (x, y) in [(82, 240), (83, 240), (82, 246), (83, 246)] {
        assert_eq!(pixel(&inactive_large, x, y), 15, "large inactive short row ({x},{y})");
    }
}

#[test]
fn target_projection_override_is_scoped_to_target_symbology() {
    use std::cell::RefCell;

    let player = test_player();
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let base_seen = RefCell::new(Vec::new());
    let target_seen = RefCell::new(Vec::new());
    let project = |x: i64, y: i64, z: i64| {
        base_seen.borrow_mut().push((x, y, z));
        Some((160, 100))
    };
    let target_project = |x: i64, y: i64, z: i64| {
        target_seen.borrow_mut().push((x, y, z));
        Some((40, 50))
    };
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: Some(TargetSymbol {
            x: 40,
            z: 60,
            alt: 50,
        }),
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [
            Some(MemoryTargetSymbol {
                symbol: TargetSymbol {
                    x: 10,
                    z: 30,
                    alt: 20,
                },
                revealed: false,
                label: None,
            }),
            None,
            None,
            None,
            None,
            None,
        ],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Rockets,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: Some(&target_project),
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);
    targeting::draw_target_symbol(&mut frame, None, colors, &input);
    assert_eq!(
        target_seen.borrow().as_slice(),
        &[(10, 20, 30), (40, 50, 60)],
        "memory and active target markers must both use the renderer-specific target projection"
    );
    assert!(
        base_seen.borrow().is_empty(),
        "target symbology must not fall back to the shared software projector when an override is present"
    );
}

fn landing_cue_frame(distance: u32, hover: bool) -> Frame {
    let player = test_player();
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let project = |_: i64, _: i64, _: i64| Some((160, 100));
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None,
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: hover,
        landing_cue: Some(cg_core::sim::LandingCue {
            horizontal_distance: distance,
            effective_radius: 200,
        }),
        selected_weapon: cg_core::WeaponSlot::Cannon,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);
    draw_velocity_vector(&mut frame, colors, &input);
    frame
}

#[test]
fn landing_circle_radius_shrinks_toward_deck_center_and_hover_gates_it() {
    // 320-wide oracle formula: (320>>4) * distance / effective_radius.
    // Distances 100 and 50 against radius 200 therefore give exact x
    // radii 10 and 5 about the fixed velocity origin x=160,y=150.
    let far = landing_cue_frame(100, true);
    assert_eq!(
        far.pixels[150 * 320 + 170],
        11,
        "outer distance draws radius-10 right extremum"
    );
    assert_eq!(
        far.pixels[150 * 320 + 150],
        11,
        "outer distance draws radius-10 left extremum"
    );
    assert_eq!(
        far.pixels[130 * 320 + 140],
        11,
        "dotted pad reference starts at its top-left corner"
    );

    let near = landing_cue_frame(50, true);
    assert_eq!(
        near.pixels[150 * 320 + 170],
        0,
        "half the distance removes the radius-10 extremum"
    );
    assert_eq!(
        near.pixels[150 * 320 + 165],
        11,
        "half the distance leaves the radius-5 extremum"
    );
    assert_eq!(near.pixels[150 * 320 + 155], 11);

    let hover_off = landing_cue_frame(100, false);
    assert_eq!(
        hover_off.pixels[150 * 320 + 170],
        0,
        "byte6 bit 0x40 gates the ellipse"
    );
    assert_eq!(
        hover_off.pixels[130 * 320 + 140],
        0,
        "byte6 bit 0x40 gates the pad reference"
    );
}

#[test]
fn landing_circle_radius_three_or_less_is_not_drawn() {
    let frame = landing_cue_frame(30, true); // radius exactly 3
    assert_eq!(
        frame.pixels[130 * 320 + 140],
        11,
        "the dotted reference still draws"
    );
    assert_eq!(
        frame.pixels[150 * 320 + 163],
        0,
        "oracle radius gate is strict: greater than three only"
    );
    assert_eq!(
        frame.pixels[150 * 320 + 155],
        11,
        "hover pass draws the left two-pixel reference tick"
    );
    assert_eq!(
        frame.pixels[150 * 320 + 156],
        11,
        "reference tick has the oracle word-write footprint"
    );
    assert_eq!(
        frame.pixels[145 * 320 + 160],
        11,
        "hover pass draws the upper centered reference tick"
    );

    let hover_off = landing_cue_frame(30, false);
    assert_eq!(
        hover_off.pixels[150 * 320 + 155],
        0,
        "byte6 bit 0x40 also gates the fixed ticks"
    );
}

#[test]
fn cannon_sight_point_uses_gun_servos_and_fixed_bias() {
    let mut player = test_player();
    player.dynamics.gun_azimuth = 0x4000_0000;
    player.dynamics.gun_elevation = 0x0100_0000;
    let camera = (player.x, player.z, player.alt);
    let (x, y, z) = cannon_mount_sight_world_point(&player, camera, 0x100_0000, 0);

    // A quarter-circle azimuth servo trains physical forward onto
    // negative x. This is the regression the old boresight-only sight
    // missed: the point is no longer on the yaw-zero aircraft centerline.
    assert!(x < -0xf0_0000, "azimuth-servoed aim x={x:x}");
    assert!(z.abs() < 0x10_0000, "azimuth-servoed aim z={z:x}");

    // With no pitch servo, the oracle subtracted sight bias is a small
    // nose-down correction and lowers the flat-attitude aim point by
    // exactly the native negative-longitudinal rotation helper result.
    player.dynamics.gun_azimuth = 0;
    player.dynamics.gun_elevation = 0;
    let (_, biased_y, _) = cannon_mount_sight_world_point(&player, camera, 0x100_0000, 0);
    let (_, _, expected_dy) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -0x100_0000,
        0,
        cg_mission::TransformEntry {
            pitch: CANNON_SIGHT_PITCH_BIAS.wrapping_neg(),
            roll: 0,
            yaw: 0,
        },
    );
    assert_eq!(biased_y - player.alt, i64::from(expected_dy));
    assert!(
        biased_y < player.alt,
        "the oracle sight bias lowers the zero-servo aim"
    );
    assert!(
        y > biased_y,
        "positive elevation-servo pitch raises the aim in oracle object-angle convention"
    );
}

#[test]
fn cannon_and_rocket_sights_use_their_distinct_servos() {
    use std::cell::RefCell;
    let mut player = test_player();
    player.dynamics.gun_azimuth = 0x4000_0000;
    player.dynamics.rocket_pitch_offset = 0x0100_0000;
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let seen = RefCell::new(Vec::new());
    let project = |x: i64, y: i64, z: i64| {
        seen.borrow_mut().push((x, y, z));
        Some((160, 100))
    };
    let mut frame = Frame::new(320, 200);

    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None,
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Cannon,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    draw_weapon_sight(&mut frame, colors, &input, None);
    let input = HudInput {
        selected_weapon: cg_core::WeaponSlot::Rockets,
        ..input
    };
    draw_weapon_sight(&mut frame, colors, &input, None);

    let points = seen.borrow();
    assert_eq!(points.len(), 2);
    let (cannon_x, _, _) = points[0];
    let (rocket_x, rocket_y, rocket_z) = points[1];
    assert!(
        cannon_x < -0xf0_0000,
        "cannon must follow the quarter-turn gun azimuth: {cannon_x:x}"
    );
    assert!(
        rocket_x.abs() <= 4,
        "rocket ignores the cannon azimuth servo at airframe yaw zero, x={rocket_x}"
    );
    assert!(
        rocket_z < -0xf0_0000,
        "rocket remains in the airframe-yaw forward direction, z={rocket_z:x}"
    );
    assert!(
        rocket_y > player.alt,
        "positive rocket pitch offset raises the aim point, y={rocket_y:x}"
    );
}

#[test]
fn enhanced_rocket_solution_point_overrides_fixed_direction_cue() {
    use std::cell::RefCell;
    let player = test_player();
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let seen = RefCell::new(Vec::new());
    let project = |x: i64, y: i64, z: i64| {
        seen.borrow_mut().push((x, y, z));
        Some((160, 100))
    };
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None,
        enhanced_rocket_solution_point: Some((0x11111, 0x22222, 0x33333)),
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Rockets,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);
    draw_weapon_sight(&mut frame, colors, &input, None);
    assert_eq!(
        seen.borrow().as_slice(),
        &[(0x11111, 0x33333, 0x22222)],
        "the `(x,z,alt)` solution point must project in `(x,alt,z)` order"
    );
}

#[test]
fn twin_cannon_reticles_project_independently() {
    use std::cell::RefCell;
    let mut player = test_player();
    player.dynamics.gun_azimuth = 0x4000_0000;
    player.dynamics.secondary_gun_azimuth = -0x4000_0000;
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let seen = RefCell::new(Vec::new());
    let project = |x: i64, y: i64, z: i64| {
        seen.borrow_mut().push((x, y, z));
        Some((160, 100))
    };
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None,
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Cannon,
        cannon_reticle_mounts: [true, true],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);

    draw_weapon_sight(&mut frame, colors, &input, None);

    let points = seen.borrow();
    assert_eq!(points.len(), 2, "both enabled cannon mounts project a reticle");
    assert!(points[0].0 < -0xf0_0000, "primary positive azimuth projects left: {:x}", points[0].0);
    assert!(points[1].0 > 0xf0_0000, "secondary negative azimuth projects right: {:x}", points[1].0);
}

#[test]
fn rocket_sight_point_is_boresight_plus_vertical_offset_when_yaw_lane_zero() {
    let mut player = test_player();
    player.yaw = 0x4000_0000;
    player.dynamics.rocket_pitch_offset = 0x0100_0000;
    let camera = (player.x, player.z, player.alt);
    let fixed = boresight_world_point(&player, camera, 0x100_0000);
    let rocket = rocket_sight_world_point(&player, camera, 0x100_0000);

    // Stock byte inputs at 004b0a04..004b0a19 use the same yaw as the fixed
    // 004afa16 reference: the oracle has no horizontal convergence servo and
    // the host lane remains zero in stock mode. The small horizontal magnitude
    // reduction here is only the cosine effect of pitching the fixed-length
    // reference vector upward.
    assert!(
        fixed.0 < -0xf0_0000 && rocket.0 < -0xf0_0000,
        "same horizontal forward sign"
    );
    assert!(
        rocket.0 > fixed.0,
        "upward pitch shortens but does not redirect horizontal reach"
    );
    assert!(
        rocket.1 > fixed.1,
        "positive oracle pitch offset is nose-up"
    );

    player.dynamics.rocket_pitch_offset = -0x0100_0000;
    let dropped = rocket_sight_world_point(&player, camera, 0x100_0000);
    assert!(
        dropped.1 < fixed.1,
        "negative offset is the below-target drop cue"
    );
    assert!(
        dropped.0 < 0 && fixed.0 < 0,
        "downward pitch remains in the same horizontal direction"
    );

    player.dynamics.rocket_pitch_offset = 0;
    assert_eq!(
        rocket_sight_world_point(&player, camera, 0x100_0000),
        fixed,
        "with no lock the zero fire-control command returns the cue exactly to the fixed reference"
    );
}

#[test]
fn rocket_sight_point_includes_enhanced_horizontal_launch_offset() {
    let mut player = test_player();
    player.yaw = 0x1000_0000;
    player.dynamics.rocket_yaw_offset = 0x0200_0000;
    let camera = (player.x, player.z, player.alt);
    let mut yawed = player.clone();
    yawed.yaw = player
        .yaw
        .wrapping_add(player.dynamics.rocket_yaw_offset as u32);
    yawed.dynamics.rocket_yaw_offset = 0;

    assert_eq!(
        rocket_sight_world_point(&player, camera, 0x100_0000),
        boresight_world_point(&yawed, camera, 0x100_0000),
        "the I-beam must project the same horizontal launch attitude the enhanced rocket consumes"
    );
}

#[test]
fn rocket_render_has_fixed_reference_plus_dropping_ibeam_without_lock() {
    use std::cell::RefCell;
    let mut player = test_player();
    player.dynamics.rocket_pitch_offset = -0x0100_0000;
    let base_alt = player.alt;
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let fonts = HudFonts {
        hud8: None,
        hud12: None,
        hud16: None,
        hud24: None,
        hud32: None,
    };
    let seen = RefCell::new(Vec::new());
    let project = |x: i64, y: i64, z: i64| {
        let screen_y = 120 - ((y - base_alt) / 0x1_0000) as i32;
        seen.borrow_mut().push((x, y, z, screen_y));
        Some((160, screen_y))
    };
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None, // no lock: the shape is still not target-gated
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Rockets,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: None,
        ground_gun_sight: None,
        ground_platform: false,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);
    render_oracle_hud(&mut frame, &fonts, colors, &input);

    let points = seen.borrow();
    assert_eq!(
        points.len(),
        2,
        "fixed reference plus rocket I-beam are exactly two projections"
    );
    let fixed = points[0];
    let moving = points[1];
    assert_eq!(
        moving.0, fixed.0,
        "at zero yaw there is no lateral convergence"
    );
    assert!(
        moving.2 > fixed.2,
        "pitching the fixed-length vector down slightly shortens forward reach"
    );
    assert!(
        fixed.2 - moving.2 < 0x2000,
        "that cosine effect is small; it is not a target-convergence solution"
    );
    assert!(
        moving.1 < fixed.1,
        "negative launch offset drops below the fixed reference"
    );
    assert!(
        moving.3 > fixed.3,
        "that world drop projects lower on screen in this level-camera harness"
    );

    let fixed_sy = fixed.3;
    let moving_sy = moving.3;
    assert_eq!(
        frame.pixels[(fixed_sy * 320 + 158) as usize],
        11,
        "fixed left inner arm/tick"
    );
    assert_eq!(
        frame.pixels[(fixed_sy * 320 + 162) as usize],
        11,
        "fixed right inner arm/tick"
    );
    assert_eq!(
        frame.pixels[(fixed_sy * 320 + 160) as usize],
        0,
        "fixed reference has no centre pixel"
    );
    assert_eq!(
        frame.pixels[(moving_sy * 320 + 160) as usize],
        11,
        "moving I-beam centre stem"
    );
}

#[test]
fn cannon_sight_draws_box_and_outward_ticks() {
    let mut frame = Frame::new(320, 200);
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    draw_cannon_sight(&mut frame, colors, 160, 100);
    let box_half_width = (320 + 0x40) >> 7;
    let box_half_height = (200 + 0x40) >> 7;
    let (left, right, top, bottom) = (
        160 - box_half_width,
        160 + box_half_width,
        100 - box_half_height,
        100 + box_half_height,
    );
    // Box corners drawn.
    assert_eq!(frame.pixels[(top * 320 + left) as usize], 11);
    assert_eq!(frame.pixels[(bottom * 320 + right) as usize], 11);
    let mid_y = (top + bottom) >> 1;
    let half_width = (right - left) >> 1;
    // Outward left tick one pixel outside the box edge.
    assert_eq!(frame.pixels[(mid_y * 320 + left - half_width) as usize], 11);
    assert_eq!(
        frame.pixels[(mid_y * 320 + right + half_width) as usize],
        11
    );
    // Upward-only vertical tick above the box top.
    let mid_x = (left + right) >> 1;
    let half_height = (bottom - top) >> 1;
    assert_eq!(
        frame.pixels[((top - half_height) * 320 + mid_x) as usize],
        11
    );
    // No downward tick and no center pixel.
    assert_eq!(frame.pixels[((bottom + 1) * 320 + mid_x) as usize], 0);
    assert_eq!(frame.pixels[(100 * 320 + 160) as usize], 0);
}

fn ground_ballistic_test_frame(
    class: cg_core::GroundCannonClass,
    muzzle_velocity: i32,
    projection_divisor: i64,
) -> Frame {
    ground_ballistic_test_frame_with_roll(class, muzzle_velocity, projection_divisor, 0)
}

fn ground_ballistic_test_frame_with_roll(
    class: cg_core::GroundCannonClass,
    muzzle_velocity: i32,
    projection_divisor: i64,
    roll: u32,
) -> Frame {
    let mut player = test_player();
    player.roll = roll;
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let camera_alt = player.alt;
    // Orthographic test projection: angular pitch changes become vertical
    // screen displacement at `projection_divisor` world units per pixel.
    // Halving the divisor is the test harness's 2x optical zoom.
    let project = move |x: i64, y: i64, _z: i64| {
        Some((
            160 + (x / projection_divisor) as i32,
            100 - ((y - camera_alt) / projection_divisor) as i32,
        ))
    };
    let input = HudInput {
        player: &player,
        tick: 0,
        next_waypoint: None,
        next_next_waypoint: None,
        target: None,
        enhanced_rocket_solution_point: None,
        waypoint_name: None,
        target_label: None,
        memory_targets: [None; 6],
        target_persistence_elapsed: false,
        target_visible: true,
        target_in_envelope: true,
        target_high_priority_enemy: false,
        target_mission_tracked: false,
        detail: 3,
        hellfire_range_bar: None,
        altitude_lock_active: false,
        hover_hold_active: false,
        landing_cue: None,
        selected_weapon: cg_core::WeaponSlot::Cannon,
        cannon_reticle_mounts: [true, false],
        ground_turret_servos: Some((0, 0)),
        ground_gun_sight: Some(GroundGunSightInput {
            class,
            muzzle_velocity,
        }),
        ground_platform: true,
        optical_zoom_scalar: 0x4000_0000,
        camera_position: (player.x, player.z, player.alt),
        project_world: &project,
        target_project_world: None,
        project_rotated: None,
        alt_rate_marker: 0,
        radar: None,
        overspeed_threshold: 166,
    };
    let mut frame = Frame::new(320, 200);
    draw_weapon_sight(&mut frame, colors, &input, None);
    frame
}

fn plus_dot_centers(frame: &Frame, pen: u8) -> Vec<(i32, i32)> {
    let mut centers = Vec::new();
    for y in 1..frame.height as i32 - 1 {
        for x in 1..frame.width as i32 - 1 {
            let index = |x: i32, y: i32| (y * frame.width as i32 + x) as usize;
            if frame.pixels[index(x, y)] == pen
                && frame.pixels[index(x - 1, y)] == pen
                && frame.pixels[index(x + 1, y)] == pen
                && frame.pixels[index(x, y - 1)] == pen
                && frame.pixels[index(x, y + 1)] == pen
            {
                centers.push((x, y));
            }
        }
    }
    centers
}

fn lowest_pen_row_on_column(frame: &Frame, pen: u8, x: i32) -> Option<i32> {
    (0..frame.height as i32)
        .rev()
        .find(|&y| frame.pixels[(y * frame.width as i32 + x) as usize] == pen)
}

fn dense_pen_rows(frame: &Frame, pen: u8, center_x: i32, half_span: i32, minimum: usize) -> Vec<i32> {
    (0..frame.height as i32)
        .filter(|&y| {
            (center_x - half_span..=center_x + half_span)
                .filter(|&x| frame.pixels[(y * frame.width as i32 + x) as usize] == pen)
                .count()
                >= minimum
        })
        .collect()
}

fn pen_row_midpoint(frame: &Frame, pen: u8, y: i32, center_x: i32, half_span: i32) -> Option<i32> {
    let mut columns = (center_x - half_span..=center_x + half_span).filter(|&x| {
        frame.pixels[(y * frame.width as i32 + x) as usize] == pen
    });
    let first = columns.next()?;
    let last = columns.last().unwrap_or(first);
    Some((first + last) / 2)
}

#[test]
fn ground_ballistic_drop_uses_projectile_gravity_and_velocity() {
    let velocity = cg_core::vehicle::muzzle_velocity_fps(600);
    let drop_200_units = cg_core::sim::direct_fire_ballistic_drop(
        cg_mission::position_units_for_feet(600),
        velocity,
    );
    let drop_200_feet = drop_200_units as f64 / cg_mission::POSITION_UNITS_PER_FOOT as f64;
    assert!(
        (11.0..13.0).contains(&drop_200_feet),
        "600 ft/s projectile drops about twelve feet over 200 yards: {drop_200_feet}"
    );
    let drop_100 = ground_drop_angle_for_yards(100, velocity);
    let drop_200 = ground_drop_angle_for_yards(200, velocity);
    let drop_400 = ground_drop_angle_for_yards(400, velocity);
    assert!(drop_100 > 0.0 && drop_100 < drop_200 && drop_200 < drop_400);

    let fast_drop_400 = ground_drop_angle_for_yards(400, velocity * 2);
    let ratio = drop_400 / fast_drop_400;
    assert!(
        (3.5..4.25).contains(&ratio),
        "doubling velocity approximately quarters holdover; ratio={ratio}"
    );
    assert_eq!(ground_drop_angle_for_yards(400, 0), 0.0);
}

#[test]
fn medium_ground_gun_drop_dots_are_centered_and_velocity_scaled() {
    let velocity = cg_core::vehicle::muzzle_velocity_fps(600);
    let frame = ground_ballistic_test_frame(cg_core::GroundCannonClass::Medium, velocity, 16_384);
    let centers = plus_dot_centers(&frame, 12);
    assert!(centers.len() == 4, "100/200/300/400-yard dots: {centers:?}");
    assert!(
        centers.iter().all(|&(x, _)| x == 160),
        "medium drop dots must stay on the reticle centerline: {centers:?}"
    );
    assert!(
        centers.iter().all(|&(x, y)| {
            [(x - 1, y - 1), (x + 1, y - 1), (x - 1, y + 1), (x + 1, y + 1)]
                .iter()
                .all(|&(dx, dy)| frame.pixels[(dy * 320 + dx) as usize] == 12)
        }),
        "medium drop dots use the bold filled 3x3 footprint"
    );
    assert!(
        centers.windows(2).all(|pair| pair[1].1 > pair[0].1),
        "drop dots descend in range order: {centers:?}"
    );
    assert!(centers[0].1 > 100, "first dot is below the barrel reference");

    let fast = ground_ballistic_test_frame(cg_core::GroundCannonClass::Medium, velocity * 2, 16_384);
    let slow_bottom = lowest_pen_row_on_column(&frame, 12, 160).unwrap();
    let fast_bottom = lowest_pen_row_on_column(&fast, 12, 160).unwrap();
    assert!(
        fast_bottom - 100 < slow_bottom - 100,
        "higher muzzle velocity compresses the reticle drop ladder: slow={slow_bottom}, fast={fast_bottom}"
    );
}

#[test]
fn medium_ground_gun_drop_dots_follow_world_vertical_when_hull_rolled() {
    let velocity = cg_core::vehicle::muzzle_velocity_fps(600);
    let frame = ground_ballistic_test_frame_with_roll(
        cg_core::GroundCannonClass::Medium,
        velocity,
        16_384,
        cg_mission::oracle_angle_degrees(20),
    );
    let centers = plus_dot_centers(&frame, 12);
    assert!(centers.len() == 4, "rolled-hull drop dots: {centers:?}");
    assert!(
        centers.iter().all(|&(x, _)| (x - 160).abs() <= 1),
        "gravity holdover must not lean with the chassis: {centers:?}"
    );
    assert!(centers.windows(2).all(|pair| pair[1].1 > pair[0].1));
}

#[test]
fn heavy_ground_gun_tree_follows_world_vertical_when_hull_rolled() {
    let velocity = cg_core::vehicle::muzzle_velocity_fps(600);
    let frame = ground_ballistic_test_frame_with_roll(
        cg_core::GroundCannonClass::Heavy,
        velocity,
        16_384,
        cg_mission::oracle_angle_degrees(20),
    );
    let rows = dense_pen_rows(&frame, 12, 160, 10, 5);
    assert!(rows.len() == 4, "rolled-hull heavy rows: {rows:?}");
    for row in rows.iter().take(2).copied() {
        let midpoint = pen_row_midpoint(&frame, 12, row, 160, 10).unwrap();
        assert!(
            (midpoint - 160).abs() <= 1,
            "heavy row {row} must stay on the gravity centerline rather than leaning with the hull: midpoint={midpoint}"
        );
    }
}

#[test]
fn medium_ground_gun_drop_positions_scale_with_projection_zoom() {
    let velocity = cg_core::vehicle::muzzle_velocity_fps(600);
    let base = ground_ballistic_test_frame(cg_core::GroundCannonClass::Medium, velocity, 16_384);
    let zoomed = ground_ballistic_test_frame(cg_core::GroundCannonClass::Medium, velocity, 8_192);
    let base_centers = plus_dot_centers(&base, 12);
    let zoomed_centers = plus_dot_centers(&zoomed, 12);
    assert_eq!(base_centers.len(), 4);
    assert_eq!(zoomed_centers.len(), 4);

    let base_drop = base_centers[3].1 - 100;
    let zoomed_drop = zoomed_centers[3].1 - 100;
    assert!(
        zoomed_drop >= base_drop * 2 - 2 && zoomed_drop <= base_drop * 2 + 2,
        "2x projection zoom must double angular drop displacement: base={base_drop}, zoomed={zoomed_drop}"
    );
}

#[test]
fn heavy_ground_gun_tree_rows_are_ordered_sparse_and_velocity_scaled() {
    let velocity = cg_core::vehicle::muzzle_velocity_fps(600);
    let frame = ground_ballistic_test_frame(cg_core::GroundCannonClass::Heavy, velocity, 16_384);
    let rows = dense_pen_rows(&frame, 12, 160, 10, 5);
    assert_eq!(rows.len(), 4, "200/400/600/800-yard horizontal notches: {rows:?}");
    assert!(rows.iter().all(|&y| y > 100), "notches drop below battle zero");
    assert!(
        rows.windows(2).all(|pair| pair[1] > pair[0]),
        "notches descend in range order: {rows:?}"
    );
    // Linear drop at the target grows quadratically, but a reticle is an
    // angular instrument: that drop is divided by the row's range. With the
    // direct-fire model's constant velocity and no drag, equal 200-yard
    // increments therefore produce nearly equal angular/visual spacing.
    let gaps = rows
        .windows(2)
        .map(|pair| pair[1] - pair[0])
        .collect::<Vec<_>>();
    assert!(
        gaps.iter().max().unwrap() - gaps.iter().min().unwrap() <= 1,
        "no-drag angular holdover rows are nearly evenly spaced: rows={rows:?} gaps={gaps:?}"
    );

    let long_row = rows[2];
    let marks_outside_notch = (130i32..=190i32)
        .filter(|&x| (x - 160).abs() > 10)
        .filter(|&x| frame.pixels[(long_row * 320 + x) as usize] == 12)
        .count();
    assert_eq!(
        marks_outside_notch, 0,
        "heavy tree stays clean: no lead dots outside the range notches"
    );

    let fast = ground_ballistic_test_frame(cg_core::GroundCannonClass::Heavy, velocity * 2, 16_384);
    let fast_rows = dense_pen_rows(&fast, 12, 160, 10, 5);
    assert_eq!(fast_rows.len(), 4);
    assert!(
        fast_rows[3] - 100 < rows[3] - 100,
        "higher muzzle velocity compresses the heavy tree"
    );
}

#[test]
fn fixed_boresight_reference_matches_oracle_arm_geometry() {
    assert_eq!(boresight_reference_metrics(320, 200), (2, 6, 2));
    assert_eq!(boresight_reference_metrics(640, 480), (3, 11, 4));
    let mut frame = Frame::new(320, 200);
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    draw_boresight_reference_shape(&mut frame, colors, 160, 100);

    // 320×200 byte arithmetic: inner gap 2, outward arm 6, downward tick 2.
    // Left horizontal arm is x=152..=158 inclusive; right is 162..=168.
    for x in [152, 158, 162, 168] {
        assert_eq!(frame.pixels[100 * 320 + x], 11, "horizontal arm x={x}");
    }
    for x in [151, 159, 160, 161, 169] {
        assert_eq!(frame.pixels[100 * 320 + x], 0, "gap/outside pixel x={x}");
    }
    // Downward-only ticks at the inner endpoints, inclusive through y=102.
    for x in [158, 162] {
        assert_eq!(frame.pixels[102 * 320 + x], 11, "downward tick x={x}");
        assert_eq!(frame.pixels[99 * 320 + x], 0, "no upward tick x={x}");
    }
}

#[test]
fn rocket_ibeam_has_no_vertical_edge_lines() {
    let mut frame = Frame::new(320, 200);
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    draw_rocket_ibeam(&mut frame, colors, 160, 100);
    let box_half_width = (320 + 0x40) >> 7;
    let box_half_height = (200 + 0x20) >> 6;
    let (left, right, top, bottom) = (
        160 - box_half_width,
        160 + box_half_width,
        100 - box_half_height,
        100 + box_half_height,
    );
    // Top and bottom horizontal lines present.
    assert_eq!(frame.pixels[(top * 320 + left) as usize], 11);
    assert_eq!(frame.pixels[(bottom * 320 + right) as usize], 11);
    // Center vertical present.
    assert_eq!(
        frame.pixels[(((top + bottom) / 2) * 320 + 160) as usize],
        11
    );
    // No vertical edge lines at left/right mid-height.
    let mid = (top + bottom) / 2;
    assert_eq!(frame.pixels[(mid * 320 + left) as usize], 0);
    assert_eq!(frame.pixels[(mid * 320 + right) as usize], 0);
}

fn radar_shape_grid(shape: &[(i8, i8, u8)], extent: i8) -> Vec<String> {
    (-extent..=extent)
        .map(|y| {
            (-extent..=extent)
                .map(|x| {
                    shape
                        .iter()
                        .find(|&&(ox, oy, _)| ox == x && oy == y)
                        .map(|&(_, _, role)| if role != 0 { 'P' } else { 'S' })
                        .unwrap_or('.')
                })
                .collect()
        })
        .collect()
}

#[test]
fn radar_scope_geometry_matches_640x480_oracle_values() {
    let geometry = radar_scope_geometry(640, 480);
    assert_eq!((geometry.center_x, geometry.center_y), (560, 120));
    // 640×480 pixel aspect is exactly 1.0: oracle framebuffer captures
    // show a true 53-pixel-radius circle (outline top row 67, tips at
    // x507/x613 on row 120, bottom caps at row 172).
    assert_eq!((geometry.radius_x, geometry.radius_y), (53, 53));
    assert_eq!(
        (geometry.left, geometry.right, geometry.top, geometry.bottom),
        (507, 613, 67, 173)
    );
}

#[test]
fn radar_scope_remains_circular_on_wide_square_pixel_frames() {
    assert_eq!(radar_scope_aspect_q16(1280, 800), 0x1_0000);
    let geometry = radar_scope_geometry(1280, 800);
    assert_eq!(geometry.radius_x, geometry.radius_y);
}

#[test]
fn radar_blip_shapes_match_byte_decoded_pixel_grids() {
    assert_eq!(
        radar_shape_grid(radar_blip_shape(false, false), 2),
        vec!["..S..", ".SPS.", "SPPPS", ".SPS.", "..S.."],
        "normal small-pitch grid"
    );
    assert_eq!(
        radar_shape_grid(radar_blip_shape(false, true), 2),
        vec![".SSS.", "SPPPS", "SPPPS", "SPPPS", ".SSS."],
        "normal large-pitch grid"
    );
    assert_eq!(
        radar_shape_grid(radar_blip_shape(true, false), 2),
        vec![".SSS.", "SPSPS", "SPPPS", "SPSPS", ".SSS."],
        "class-6 small-pitch grid"
    );
    assert_eq!(
        radar_shape_grid(radar_blip_shape(true, true), 3),
        vec!["..SSS..", ".SPSPS.", "SSPSPSS", "SSPPPSS", "SSPSPSS", ".SPSPS.", "..SSS.."],
        "class-6 large-pitch grid"
    );
}

#[test]
fn radar_transform_projection_and_pseudoabs_edges_are_fixed_point_exact() {
    let transform = radar_transform(640, 480, 0).unwrap();
    assert_eq!((transform.sin_scale, transform.cos_scale), (0, 0x411));
    let quarter = (RADAR_WORLD_SPAN / 4) as i32;
    assert_eq!(
        radar_project_delta(&transform, 0, quarter),
        Some((560, 133))
    );
    assert!(
        radar_coarse_in_range(-((RADAR_WORLD_SPAN + 1) as i32), 0),
        "negative pseudoabs is abs-1 and passes at the edge"
    );
    assert!(
        !radar_coarse_in_range((RADAR_WORLD_SPAN + 1) as i32, 0),
        "positive inputs use the unadjusted value"
    );
}

#[test]
fn radar_eligibility_is_bit_exact_including_negative_counts() {
    assert!(
        !radar_object_eligible(0x20, Some(6), 1),
        "bit 0x02 is mandatory even for class 6"
    );
    assert!(
        radar_object_eligible(0x02, Some(6), 0),
        "class 6 bypasses count/priority only"
    );
    assert!(
        !radar_object_eligible(0x02, Some(0), 0),
        "ordinary untracked nonpriority objects are hidden"
    );
    assert!(
        radar_object_eligible(0x02, Some(0), -1),
        "the count test is nonzero, not positive"
    );
    assert!(
        radar_object_eligible(0x02 | 0x20, Some(0), 0),
        "high priority passes without a count"
    );
    assert!(
        !radar_object_eligible(0x02, None, 0),
        "a null type pointer is not class 6"
    );
}

#[test]
fn radar_blip_colors_follow_exact_overwrite_chain() {
    let radar_pens = RadarPens {
        white: 1,
        salmon: 2,
        green: 3,
        cyan: 4,
        yellow: 5,
        orange: 6,
        black: 7,
    };
    let object = |flags, slot, count, wingman| RadarObject {
        slot,
        x: 0,
        z: 0,
        flags,
        type_class: Some(0),
        mission_remaining_count: count,
        target_link: -1,
        terrain_visible: true,
        is_wingman: wingman,
    };

    assert_eq!(
        radar_blip_colors(&object(0x02, 20, 0, false), 0, radar_pens),
        (5, 7),
        "plain objects stay yellow/black"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02 | 0x80, 20, 0, false), 0, radar_pens).0,
        5,
        "bit 0x80 is not tested"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02 | 0x20, 20, 0, false), 0, radar_pens).0,
        3,
        "high priority without bad-team bit is green"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02 | 0x20 | 0x40, 20, 0, false), 0, radar_pens).0,
        5,
        "bad-team overwrite returns to yellow"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02 | 0x20 | 0x40 | 0x10, 20, 0, false), 0, radar_pens).0,
        2,
        "nested air bit produces salmon"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02 | 0x20 | 0x40 | 0x10, 20, 0, true), 0, radar_pens).0,
        4,
        "wingman overwrites primary cyan"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02 | 0x20 | 0x40 | 0x10, 9, 0, false), 0, radar_pens).0,
        4,
        "low slots overwrite primary cyan"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02, 20, -1, false), 0, radar_pens).1,
        6,
        "nonzero objective count produces orange secondary"
    );
    assert_eq!(
        radar_blip_colors(&object(0x02, 20, -1, false), 20, radar_pens),
        (1, 6),
        "self is final primary overwrite only"
    );
}

#[test]
fn radar_threat_line_is_reverse_target_link_and_terrain_mask_hides_it() {
    let radar_pens = RadarPens {
        white: 1,
        salmon: 30,
        green: 3,
        cyan: 4,
        yellow: 5,
        orange: 6,
        black: 7,
    };
    let colors = HudColors {
        primary: 11,
        secondary: 12,
        warning: 13,
        warning_dim: 15,
        inset: 14,
    };
    let distance = (RADAR_WORLD_SPAN / 4) as i32;
    let object = |target_link, terrain_visible| RadarObject {
        slot: 20,
        x: 0,
        z: distance,
        flags: 0x02 | 0x20,
        type_class: Some(0),
        mission_remaining_count: 0,
        target_link,
        terrain_visible,
        is_wingman: false,
    };
    let draw = |object: RadarObject| {
        let mut frame = Frame::new(640, 480);
        let input = RadarScopeInput {
            objects: &[object],
            player_slot: 0,
            player_x: 0,
            player_z: 0,
            camera_yaw: 0,
            terrain_mask: true,
            paint_timer: 0,
            pens: radar_pens,
        };
        draw_radar_scope(&mut frame, colors, &input, 0);
        frame.pixels.iter().filter(|&&pixel| pixel == 30).count()
    };

    let threat_pixels = draw(object(0, true));
    assert!(
        threat_pixels >= 5,
        "reverse target link draws a salmon line toward ownship, got {threat_pixels}"
    );
    assert_eq!(
        draw(object(-1, true)),
        0,
        "the player's own target lock is not a radar threat line"
    );
    assert_eq!(
        draw(object(0, false)),
        0,
        "terrain masking suppresses both blip and threat line"
    );
}
