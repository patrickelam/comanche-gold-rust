use super::*;

// ---------------------------------------------------------------------------
// Waypoint stakes (hud-geometry-spec §7, oracle 004b1205/004b12e2)
// ---------------------------------------------------------------------------

/// Waypoint stake/lollipop, spec §7.3: a single vertical clipped line of
/// span `screen_height>>5`, with font glyph `0x10+(index&0xf)` above it at
/// `text_y = y2 - font_metric + 1`.
fn draw_one_waypoint_stake(
    frame: &mut Frame,
    font: Option<&FntFont>,
    input: &HudInput<'_>,
    waypoint: WaypointSymbol,
    pen: u8,
) {
    let Some((screen_x, base_y)) = (input.project_world)(waypoint.x, waypoint.alt, waypoint.z)
    else {
        return;
    };
    let stake_height = frame.height as i32 >> 5;
    let top = base_y - stake_height;
    draw_line_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        screen_x,
        base_y,
        screen_x,
        top,
        pen,
    );
    if let Some(font) = font {
        let code = 16u8 + (waypoint.index as u8 & 15);
        let label = if font.glyph(code).is_some() {
            font_glyph_string(code, String::new())
        } else {
            format!("{}", waypoint.index)
        };
        // text_y = y2 - font_metric(+5) + 1. Per the FONTMGR convention of
        // spec §9.2 the input row is the glyph-cell top, not a baseline.
        let cell_top = top - i32::from(font.cell_height) + 1;
        let text_x = centered_start_x(font, screen_x, &label);
        let _ = draw_text(frame, font, text_x, cell_top, &label, pen);
    }
}

/// Waypoint stake pass, spec §7.1: the following waypoint is drawn first in
/// the secondary pen with font bank `4+class`; the active waypoint is drawn
/// second in the primary pen with the next larger font bank `5+class`.
pub(crate) fn draw_waypoint_stake(
    frame: &mut Frame,
    fonts: &HudFonts,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let following_font = fonts.for_width(frame.width);
    let active_font = fonts.for_width_next_size(frame.width);
    if let Some(waypoint) = input.next_next_waypoint {
        draw_one_waypoint_stake(frame, following_font, input, waypoint, colors.secondary);
    }
    if let Some(waypoint) = input.next_waypoint {
        draw_one_waypoint_stake(frame, active_font, input, waypoint, colors.primary);
    }
}

/// Oracle compass-tape display heading: the tape runs counter-rotating, so
/// the printed heading is the negated yaw converted to degrees,
/// `((2^32 - yaw) * 360) >> 32`. The tape marks and the waypoint marker ride
/// in the same negated angular domain.
fn heading_degrees(yaw: u32) -> i32 {
    ((yaw.wrapping_neg() as u64 * 360) >> 32) as i32
}

fn signed_degrees_delta(value_degrees: i32, reference_degrees: i32) -> i32 {
    (value_degrees - reference_degrees + 540).rem_euclid(360) - 180
}

fn waypoint_bearing_degrees(player: &Object, x: i64, z: i64) -> i32 {
    let delta_x = (x - player.x) as f64;
    let delta_z = (z - player.z) as f64;
    if delta_x == 0.0 && delta_z == 0.0 {
        return heading_degrees(player.yaw);
    }
    // Oracle yaw zero faces negative world z; positive yaw rotates the nose
    // toward negative world x. The matching physical-forward polar form is
    // atan2(-x,-z), not the positive-longitudinal/aft atan2(x,z).
    let deg = (-delta_x).atan2(-delta_z).to_degrees();
    deg.rem_euclid(360.0) as i32
}

/// Waypoint-bearing glyph selection from oracle 004af6b9. The oracle angular
/// clamp is `(DAT_00429882>>1)-(DAT_00429882>>6)`; with the default angular
/// full-scale `0x40000000` that is `0x1f000000`, exactly 45 degrees. Inside
/// the clamp the compass draws custom font glyph 0x1a; outside it clamps the
/// marker to the tape edge and uses arrow glyphs 0x1c/0x1d.
#[cfg(test)]
pub fn compass_waypoint_glyph(signed_diff_degrees: i32, half_window_degrees: i32) -> u8 {
    if signed_diff_degrees > half_window_degrees {
        28
    } else if signed_diff_degrees < -half_window_degrees {
        29
    } else {
        26
    }
}

/// Compass tape, oracle 004af6b9. The tape is a 36-entry ring of 10° marks -
/// two-digit heading-tens labels, cardinal letters N/E/S/W at ring indices
/// 0/9/18/27 - each projected through the same KX tangent projection and
/// roll shear used by the world projection, so marks spread toward the tape
/// edges rather than sitting at a fixed pixel pitch. Odd five-degree
/// positions draw the narrow tick glyph 0x1b. The display heading is negated
/// (`2^32 - yaw`), the boxed digital readout sits one text row above the
/// tape labels, and a fixed lubber line drops from the readout box to a
/// one-cell foot. The waypoint marker rides the tape at the waypoint's
/// projected screen x: inside the ±45° drawable extent it draws custom
/// caret glyph 0x1a one cell below the tape labels; outside (or behind the
/// camera) the oracle clamps to the tape edge and substitutes arrows
/// 0x1c/0x1d.
pub(crate) fn draw_compass(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let Some(font) = font else {
        return;
    };
    let player = input.player;
    let width = frame.width as i32;
    let height = frame.height as i32;
    let center_x = width / 2;
    let center_x8 = (width as i64) << 7;
    // Oracle tape vertical anchor: the heading readout cell top is height/16
    // and the tape labels ride exactly one font line advance below it.
    let heading_top = height >> 4;
    let cell_height = i32::from(font.cell_height);

    // Display heading in the negated angular domain.
    let display_yaw_units = player.yaw.wrapping_neg();
    let heading = heading_degrees(player.yaw);
    numeric_readout(
        frame,
        font,
        center_x,
        heading_top + i32::from(font.baseline_offset),
        &format!("{heading:03}"),
        colors.primary,
    );

    // Fixed lubber under the readout box: a one-cell vertical stem ending in
    // a centered horizontal foot.
    let box_bottom = heading_top + cell_height;
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        center_x,
        box_bottom + 1,
        box_bottom + cell_height,
        colors.primary,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        center_x - 6,
        center_x + 6,
        box_bottom + cell_height + 1,
        colors.primary,
    );

    // Frame projection constants: the tape's lateral tangent scale is the
    // same KX the world projection uses, sheared by the same roll pair.
    // Ground platforms pin the shear flat: the hull inherits terrain
    // attitude, so a tape that rolls with the object tilts and slides
    // vertically on every slope. The compass is a screen-fixed instrument
    // for them - pinned to the top regardless of hull pitch/roll.
    let effective_roll = if input.ground_platform { 0 } else { player.roll };
    let projection = cg_render::camera::presentation_projection(
        width as i64,
        height as i64,
        input.optical_zoom_scalar,
        0,
        effective_roll,
    );
    let projection_kx = i64::from(projection.kx);
    let (shear_a, shear_b) =
        cg_render::poly::roll_shear_coefficients(width as i64, height as i64, effective_roll);
    // Tape marks draw inside the half-window half-angle (scalar>>1), 45° for
    // the default 0x40000000 scalar.
    let tape_max_units: u32 = input.optical_zoom_scalar >> 1;
    // Ten-degree ring step in full-circle angular units: floor(2^32/36).
    const RING_STEP: u32 = ((1u64 << 32) / 36) as u32;

    // `004af6b9` byte-exact mark arithmetic. The oracle computes
    // `(sin31 * DAT_00424454) >> 1 / cos31` for the lateral term;
    // `DAT_00424454` is double this renderer's 8.8 `kx`, so the quotient
    // equals the world-projection `xraw8`. The roll-shear chain differs
    // from `00425aa0`: the a-shear consumes the raw lateral (no `*8`), the
    // b-shear consumes that a-shear RESULT (not an anchor-inclusive ybase),
    // and the final center x truncates with `>>8` - no rounding.
    let tape_label_top = heading_top + font.line_advance();
    let tape_mark = |mark_angular_delta: u32| -> Option<(i32, i32)> {
        let (sin, cos) = cg_render::camera::trig31(mark_angular_delta);
        if cos == 0 {
            return None;
        }
        let lateral_raw8 = (projection_kx * i64::from(sin)) / i64::from(cos);
        let shear_a_scaled = (shear_a as i64 * lateral_raw8) >> 32;
        let cell_top = ((shear_a_scaled >> 5) as i32).wrapping_add(tape_label_top);
        let mark_x8 = center_x8 + lateral_raw8
            + ((shear_b as i64 * shear_a_scaled) >> 32).wrapping_mul(-64);
        let mark_x = (mark_x8 >> 8) as i32;
        Some((mark_x, cell_top))
    };

    for ring_index in 0u32..36 {
        let mark_angular_delta = ring_index
            .wrapping_mul(RING_STEP)
            .wrapping_sub(display_yaw_units);
        if (mark_angular_delta as i32).unsigned_abs() > tape_max_units {
            continue;
        }
        let Some((mark_x, cell_top)) = tape_mark(mark_angular_delta) else {
            continue;
        };
        // The oracle ring table carries the cardinal letter at each multiple
        // of 90° and the two-digit tens value elsewhere.
        let label = match ring_index {
            0 => "N".to_string(),
            9 => "E".to_string(),
            18 => "S".to_string(),
            27 => "W".to_string(),
            _ => ring_index.to_string(),
        };
        let text_x = centered_start_x(font, mark_x, &label);
        let _ = draw_text(frame, font, text_x, cell_top, &label, colors.primary);
    }

    // Odd five-degree positions draw the narrow tick glyph 0x1b instead of a
    // label, at the same projected mark and sheared tape cell.
    for ring_index in 0u32..36 {
        let mark_angular_delta = ring_index
            .wrapping_mul(RING_STEP)
            .wrapping_add(RING_STEP / 2)
            .wrapping_sub(display_yaw_units);
        if (mark_angular_delta as i32).unsigned_abs() > tape_max_units {
            continue;
        }
        let Some((mark_x, cell_top)) = tape_mark(mark_angular_delta) else {
            continue;
        };
        if font.glyph(27).is_some() {
            let tick = font_glyph_string(27, String::new());
            let text_x = centered_start_x(font, mark_x, &tick);
            let _ = draw_text(frame, font, text_x, cell_top, &tick, colors.primary);
        }
    }

    // Waypoint-bearing marker, oracle `004af6b9` tail: bearing is the
    // `00453c63` vector angle of `cam - wp`, the signed difference
    // `bearing - cam_yaw` is clamp-tested against
    // `(scalar>>1)-(scalar>>6)` (±45° at the default `0x40000000`). Inside
    // the window the caret glyph 0x1a draws one cell below the tape labels;
    // right overflow substitutes 0x1c with the angle clamped to the edge;
    // left overflow substitutes 0x1d while keeping the raw angle (the mark
    // projects off the tape and FONTMGR clips it). Edge equality stays
    // on-scale - both branches test the un-reassigned difference.
    if let Some(waypoint) = input.next_waypoint {
        // `00453c63(cam - wp)` is the waypoint's bearing in the yaw domain
        // (sim.rs `bearing32` lanes). The tape projection runs in the
        // negated display domain, so the marker diff is the negation of the
        // oracle's `bearing - cam_yaw`: `yaw - bearing`.
        let bearing_units = cg_core::helicopter_dynamics::oracle_vector_angle(
            (input.camera_position.0 - waypoint.x) as i32,
            (input.camera_position.1 - waypoint.z) as i32,
        );
        let angular_clamp =
            ((input.optical_zoom_scalar >> 1) - (input.optical_zoom_scalar >> 6)) as i32;
        let mut glyph_code = 26u8;
        let mut diff_degrees = player.yaw.wrapping_sub(bearing_units) as i32;
        // Oracle tests its `bearing - yaw` difference; `diff_degrees` here is
        // the negation, so the two overflow branches mirror. The first branch
        // reclamps the angle to the tape edge; the second leaves the raw
        // angle so the mark projects off-tape.
        if diff_degrees != -angular_clamp && diff_degrees <= -angular_clamp {
            glyph_code = 28;
            diff_degrees = -angular_clamp;
        }
        if diff_degrees != angular_clamp && angular_clamp <= diff_degrees {
            glyph_code = 29;
        }
        let (sin, cos) = cg_render::camera::trig31(diff_degrees as u32);
        if cos != 0 {
            let lateral_raw8 = (projection_kx * i64::from(sin)) / i64::from(cos);
            let shear_a_scaled = (shear_a as i64 * lateral_raw8) >> 32;
            let mark_x8 = center_x8 + lateral_raw8
                + ((shear_b as i64 * shear_a_scaled) >> 32).wrapping_mul(-64);
            let mark_x = (mark_x8 >> 8) as i32;
            let mut cell_top = ((shear_a_scaled >> 5) as i32)
                .wrapping_add(tape_label_top)
                .wrapping_add(cell_height);
            if cell_top < 0 {
                cell_top = 0;
            }
            let label = if font.glyph(glyph_code).is_some() {
                font_glyph_string(glyph_code, String::new())
            } else {
                match glyph_code {
                    28 => ">".to_string(),
                    29 => "<".to_string(),
                    _ => "^".to_string(),
                }
            };
            // Two passes at the same center: black shadow one row down,
            // then the cyclic primary pen.
            let text_x = centered_start_x(font, mark_x, &label);
            let _ = draw_text(frame, font, text_x, cell_top + 1, &label, 0);
            let _ = draw_text(frame, font, text_x, cell_top, &label, colors.primary);
        }
    }
}

/// Oracle 004b18d6 standalone low-detail off-scale waypoint arrows. This
/// pass is active in detail states 1 and 2, but omitted in state 3 because
/// the full compass tape carries its own tape-edge arrows.
pub(crate) fn draw_standalone_waypoint_arrows(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let (Some(font), Some(waypoint)) = (font, input.next_waypoint) else {
        return;
    };
    let heading = heading_degrees(input.player.yaw);
    let bearing = waypoint_bearing_degrees(input.player, waypoint.x, waypoint.z);
    let diff_degrees = signed_degrees_delta(bearing, heading);
    let max_degrees = 45;
    if diff_degrees.abs() <= max_degrees {
        return;
    }
    let font_metric = i32::from(font.cell_height);
    let edge_base_y = 2 * font_metric;
    let (edge_x, edge_glyph) = if diff_degrees > 0 {
        (font_metric, 28)
    } else {
        (frame.width as i32 - font_metric, 29)
    };
    let edge_label = if font.glyph(edge_glyph).is_some() {
        font_glyph_string(edge_glyph, String::new())
    } else if diff_degrees > 0 {
        ">".to_string()
    } else {
        "<".to_string()
    };
    draw_centered_baseline(frame, font, edge_x, edge_base_y + 1, &edge_label, 0);
    draw_centered_baseline(
        frame,
        font,
        edge_x,
        edge_base_y,
        &edge_label,
        colors.primary,
    );
}
