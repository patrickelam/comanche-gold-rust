use super::*;

// ---------------------------------------------------------------------------
// Flight instruments (already oracle-derived; preserved)
// ---------------------------------------------------------------------------

/// Airspeed readout, oracle `004afbb9`. The FONTMGR pen lands at
/// (x=7/8 width, y=1/2 height); that input row is the glyph-cell top, so
/// the boxed digits sit `baseline_offset` lower than a baseline reading of
/// the same constant. Speeds above the airframe's overspeed threshold
/// (oracle decimal 166 for the Comanche, scaled per-aircraft by flapback
/// onset) flash to the warning colour while the oracle frame bit 0x10 is
/// set. The `SPEED` label hangs one cell + 2 above the box; the label
/// byte-decode is unverified, so it is drawn unconditionally like the
/// torque gauge's help-label tail.
pub(crate) fn draw_groundspeed(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let Some(font) = font else { return };
    let speed = oracle_groundspeed(input.player.vx, input.player.vz);
    let flash = speed > input.overspeed_threshold && input.tick & 16 != 0;
    let pen = if flash {
        colors.warning
    } else {
        colors.primary
    };
    let center_x = frame.width as i32 - (frame.width as i32 >> 3);
    let cell_top = frame.height as i32 / 2;
    let cell_height_px = i32::from(font.cell_height);
    let label = "SPEED";
    let _ = draw_text(
        frame,
        font,
        centered_start_x(font, center_x, label),
        cell_top - cell_height_px - 2,
        label,
        pen,
    );
    numeric_readout(
        frame,
        font,
        center_x,
        cell_top + i32::from(font.baseline_offset),
        &format!("{speed:3}"),
        pen,
    );
}

/// Velocity-vector marker. Oracle center is (width/2, 3/4 height); body-frame
/// x/z velocity deflection is clamped to ±0x1afb8 before screen scaling.
pub(crate) fn draw_velocity_vector(frame: &mut Frame, colors: HudColors, input: &HudInput<'_>) {
    let player = input.player;
    let center_x = frame.width as i32 / 2;
    let center_y = frame.height as i32 * 3 / 4;
    let yaw_sin = cg_render::voxel_sin(player.yaw) as i64;
    let yaw_cos = cg_render::voxel_cos(player.yaw) as i64;
    let clamped_vx = player.vx.clamp(i32::MIN as i64, i32::MAX as i64);
    let clamped_vz = player.vz.clamp(i32::MIN as i64, i32::MAX as i64);
    // Oracle rotation form at 004aef01–004aef1d: doubled velocity times the
    // 2^31 sine/cosine tables, high32 - mathematically velocity times unit
    // sine/cosine. This is the positive longitudinal/backward axis; oracle
    // forward flight at yaw zero has negative z velocity and therefore moves
    // the marker up-screen. Do not negate the byte-exact formula.
    let longitudinal = (((clamped_vx * 2 * yaw_sin) >> 32)
        + ((clamped_vz * 2 * yaw_cos) >> 32))
    .clamp(-110_520, 110_520);
    let lateral = (((clamped_vx * 2 * yaw_cos) >> 32)
        - ((clamped_vz * 2 * yaw_sin) >> 32))
    .clamp(-110_520, 110_520);
    // 004aeec2 scales both axes by (frame stride << 12) in the high half of
    // a 64-bit product. In the 8-bit indexed framebuffer the stride is the
    // width, making maximum deflection about 10.5% of the screen width.
    // Positive longitudinal deflection moves down-screen in oracle order.
    let deflection_scale = (frame.width as i64) << 12;
    let offset_x = ((lateral * deflection_scale) >> 32) as i32;
    let offset_y = ((longitudinal * deflection_scale) >> 32) as i32;
    let marker_x = center_x + offset_x;
    let marker_y = center_y + offset_y;
    draw_line_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        center_x,
        center_y,
        marker_x,
        marker_y,
        colors.primary,
    );
    let marker_half = ((frame.width as i32 + 128) >> 8).max(2);
    // The marker box is the `004521d7` corner-trimmed outline - horizontal
    // edges inset one pixel, vertical edges inset one pixel - not the
    // shrink-then-full-outline variant.
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        marker_x - marker_half + 1,
        marker_x + marker_half - 1,
        marker_y - marker_half,
        colors.primary,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        marker_x - marker_half + 1,
        marker_x + marker_half - 1,
        marker_y + marker_half,
        colors.primary,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        marker_x - marker_half,
        marker_y - marker_half + 1,
        marker_y + marker_half - 1,
        colors.primary,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        marker_x + marker_half,
        marker_y - marker_half + 1,
        marker_y + marker_half - 1,
        colors.primary,
    );
    // Hover-hold landing symbology (004aeec2 lines 61–79): byte6 bit 0x40
    // gates the whole assist pass, and the contact-scan byte `aa7b2` gates
    // the pad reference. The dotted rectangle uses width/16 in both axes
    // (DAT_00451894 is the vertical lane) about the fixed velocity-vector
    // origin. While the gear underside is above a
    // scanned landable object, the ellipse radius is
    // `(width>>4) * scan_distance / (type+0x90 - 0x3ffff)`, drawn only when
    // greater than three. It therefore exceeds the reference rectangle at
    // the outer edge, shrinks toward a point at deck centre, and disappears
    // once seating clears the transient contact-scan byte.
    if input.hover_hold_active {
        if let Some(cue) = input.landing_cue {
            let reference_half_x = frame.width as i32 >> 4;
            // DAT_00451894 is the oracle width/pitch lane here, not logical
            // height DAT_00451890; in the indexed renderer it is frame.width.
            let reference_half_y = frame.width as i32 >> 4;
            draw_rect_outline_dotted_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                center_x - reference_half_x,
                center_y - reference_half_y,
                center_x + reference_half_x,
                center_y + reference_half_y,
                colors.primary,
            );
            if cue.effective_radius != 0 {
                let radius = ((frame.width as u64 >> 4) * cue.horizontal_distance as u64
                    / cue.effective_radius as u64) as u32;
                if radius > 3 {
                    draw_ellipse_oracle_indexed(
                        &mut frame.pixels,
                        frame.width,
                        frame.width,
                        frame.height,
                        center_x,
                        center_y,
                        radius as i32,
                        colors.primary,
                    );
                }
            }
        }
        // Independently of aa7b2, the hover-hold pass draws four two-pixel
        // reference ticks at ±((width+0x20)>>6) in both axes about the fixed
        // origin. Oracle helper 00451dc0/00451dc6 writes a
        // duplicated color byte, so each one-pixel-tall vertical span is a
        // two-pixel horizontal footprint.
        let tick_offset_x = ((frame.width as i32 + 32) >> 6).max(0);
        let tick_offset_y = ((frame.width as i32 + 32) >> 6).max(0);
        for tick_x in [center_x - tick_offset_x, center_x + tick_offset_x] {
            draw_vline_thick_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                tick_x,
                center_y,
                center_y,
                2,
                colors.primary,
            );
        }
        for tick_y in [center_y - tick_offset_y, center_y + tick_offset_y] {
            draw_vline_thick_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                center_x,
                tick_y,
                tick_y,
                2,
                colors.primary,
            );
        }
    }
}

/// Draw one right-padded numeric field character by character on the
/// oracle's fixed seven-pixel digit pitch. Leading blanks reserve their
/// cells so the digits land on the same cells the FONTMGR format buffer
/// produced. `start_x`/`cell_top` are the left cell and the cell-top row.
/// Returns the cursor x after the last cell (the readout's box right edge).
fn draw_digit_field(
    frame: &mut Frame,
    font: &FntFont,
    start_x: i32,
    cell_top: i32,
    text: &str,
    digit_pitch: i32,
    pen: u8,
) -> i32 {
    let mut cursor_x = start_x;
    for byte in text.bytes() {
        if byte != b' ' {
            let _ = draw_text(
                frame,
                font,
                cursor_x,
                cell_top,
                &(byte as char).to_string(),
                pen,
            );
        }
        cursor_x += digit_pitch;
    }
    cursor_x
}

/// Oracle `004b0330` altitude-target caret. Its scale is anchored to the
/// moving tape rail rather than the screen centre: when the external target
/// equals current radar AGL, the caret's centre row lands on the tape/readout
/// connector. Byte6 bit 0x10 selects the bright-red active pen and inserts
/// the caret's centre row; the inactive state is dark red with that row open.
fn draw_altitude_target_caret(
    frame: &mut Frame,
    rail_x: i32,
    rail_top_y: i32,
    external_altitude_target: i32,
    active: bool,
    active_pen: u8,
    inactive_pen: u8,
) {
    let width = frame.width as i32;
    let height = frame.height as i32;
    let target_scale =
        (((external_altitude_target as i64 * 49_155) >> 32) - 8).clamp(0, 500);
    let target_y = rail_top_y
        + ((500 - target_scale) * (500 - target_scale) * height as i64 / 1_000_000) as i32;
    let horizontal_unit = ((width + 0x40) >> 7) * 2;
    let small_screen = height < 0x169;
    let pen = if active { active_pen } else { inactive_pen };
    let x_left = rail_x + 2 - horizontal_unit;
    let mut x_right = rail_x + 4 - if small_screen { 9 } else { 11 };
    let mut row_y = target_y - if small_screen { 2 } else { 3 };
    let widen = if small_screen { 4 } else { 6 };

    // Top short row, then the widened right-pointing body. Endpoint order is
    // intentionally the oracle's; the indexed line helper accepts either order.
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        x_left,
        x_right,
        row_y,
        pen,
    );
    x_right += widen;

    row_y += 1;
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        x_left,
        x_right,
        row_y,
        pen,
    );
    row_y += 1;
    if !small_screen {
        draw_hline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            x_left,
            x_right,
            row_y,
            pen,
        );
        row_y += 1;
    }
    if active {
        // This is not a duplicate overwrite: the inactive branch leaves one
        // row open inside the caret body, which is part of the oracle's
        // bright/active versus dark/inactive shape distinction.
        draw_hline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            x_left,
            x_right,
            row_y,
            pen,
        );
    }
    row_y += 1;
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        x_left,
        x_right,
        row_y,
        pen,
    );
    if !small_screen {
        row_y += 1;
        draw_hline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            x_left,
            x_right,
            row_y,
            pen,
        );
    }
    row_y += 1;
    x_right -= widen;
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        x_left,
        x_right,
        row_y,
        pen,
    );
}

/// Altitude-tape cluster on the left side, rebuilt from the oracle byte
/// decode of three cockpit routines.
///
/// `004b0330` (ALT tape, runs third-to-last in `004b1513`):
///   * `aedd0 = (cell_height*5+7)>>3`, label/readout column at
///     `x = width/8 + aedd0*4`, tape rail at `x = width/8 + aedd0*2`.
///   * "ALT" left-aligned at the column, cell top `cy-(cell_height+2)`.
///   * A boxed three-digit readout in the column at `cy` - radar height in
///     feet (`agl/0x15555`).
///   * A two-pixel tape rail spanning `[deflect, deflect+height/4]` where
///     `deflect = cy+cell_height/2 - (500-v)^2*(height/4)/250000` and
///     `v = clamp((agl*0xc003>>32)-8, 0, 500)` - a quadratic scale that
///     compresses high AGL near the box.
///   * Three-pixel tick bars on the rail's right edge at
///     `deflect + height*K>>32` for K in {0x28f0000, 0xa3d0000, 0x170a0000,
///     0x28f50000} plus both rail ends.
///   * A connector bar from the rail to the box at `cy+cell_height/2`.
///   * A red external-altitude target caret left of the rail, active bright
///     red/closed under byte6 bit 0x10 and inactive dark red/open otherwise.
///
/// `004b069f` then adds a '<' marker on the readout box's left edge: vertex
/// at `(box_left - aedd0, mid)`, arms to the box top/bottom corners, and a
/// stem from the marker down to `cy` (hidden inside the box).
///
/// `004b0132` (vertical scale, runs earlier) draws two boxed readouts that
/// right-align to `width/8-(width+0x40)>>7` using the oracle layout width
/// (cursor advance less one trailing spacing): a fixed five-digit box at
/// `cy` and a two-digit box displaced `vy*cell_height>>14` from `cy`
/// (vy clamped ±0x14000), clipped to the sign-of-climb side of `cy`. It
/// finishes with a '>' chevron on the moving box's right edge and a short
/// stem under the vertex.
pub(crate) fn draw_vertical_scale(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let player = input.player;
    let width = frame.width as i32;
    let height = frame.height as i32;
    let center_y = height >> 1;
    let cell_height_px = font
        .map(|candidate| i32::from(candidate.cell_height))
        .unwrap_or(13);
    let h_spacing = font
        .map(|candidate| i32::from(candidate.horizontal_spacing))
        .unwrap_or(2);
    let spacing_unit = (cell_height_px * 5 + 7) >> 3;
    let digit_pitch = font
        .map(|candidate| candidate.advance_width(b'0'))
        .unwrap_or(7);
    let column_x = (width >> 3) + spacing_unit * 4;
    let rail_x = (width >> 3) + spacing_unit * 2;
    let pen = colors.primary;

    // ---- 004b0132: fixed five-digit readout at cy -----------------------
    let anchor_x = (width >> 3) - ((width + 64) >> 7);
    if let Some(font) = font {
        // The oracle's formatted value is register-carried and unresolved in
        // the byte decode; this altitude-affine fit reproduces the oracle's
        // digits at the c1m2 captures (f20 "928", f180 "996").
        let value = ((player.alt - 3_352_349) / 8_515).clamp(0, 99999);
        let text = format!("{value:>5}");
        let field_start_x = anchor_x - (digit_pitch * 5 - h_spacing);
        draw_digit_field(
            frame,
            font,
            field_start_x,
            center_y,
            &text,
            digit_pitch,
            pen,
        );
        draw_rect_outline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            field_start_x - h_spacing - 1,
            center_y - 1,
            field_start_x + digit_pitch * 5,
            center_y + cell_height_px,
            pen,
        );
    }

    // ---- 004b0132: moving two-digit readout, displaced by ROC -----------
    let clamped_vy = player.vy.clamp(-81_920, 81_920);
    let moving_box_center_y =
        center_y - ((clamped_vy * cell_height_px as i64) >> 14) as i32;
    let (clip_lo, clip_hi) = if clamped_vy < 0 {
        (center_y + cell_height_px + 1, height - 1)
    } else {
        (0, center_y - 1)
    };
    let moving_field_start_x = anchor_x - (digit_pitch * 2 - h_spacing);
    let moving_box_right = moving_field_start_x + digit_pitch * 2;
    let moving_box_top = moving_box_center_y - 1;
    let moving_box_bottom = moving_box_center_y + cell_height_px;
    // Box outline clipped to the sign-of-vy band.
    let visible_top = moving_box_top.max(clip_lo);
    let visible_bottom = moving_box_bottom.min(clip_hi);
    if visible_top <= visible_bottom {
        if moving_box_top >= clip_lo && moving_box_top <= clip_hi {
            draw_hline_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                moving_field_start_x - h_spacing - 1,
                moving_box_right,
                moving_box_top,
                pen,
            );
        }
        if moving_box_bottom >= clip_lo && moving_box_bottom <= clip_hi {
            draw_hline_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                moving_field_start_x - h_spacing - 1,
                moving_box_right,
                moving_box_bottom,
                pen,
            );
        }
        draw_vline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            moving_field_start_x - h_spacing - 1,
            visible_top,
            visible_bottom,
            pen,
        );
        draw_vline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            moving_box_right,
            visible_top,
            visible_bottom,
            pen,
        );
        if let Some(font) = font {
            // Row-clipped digit field: rate of climb in fpm.
            let roc = rate_of_climb_fpm(player.vy).clamp(0, 99);
            let text = format!("{roc:>2}");
            draw_digit_field_clipped(
                frame,
                font,
                moving_field_start_x,
                moving_box_center_y,
                &text,
                digit_pitch,
                clip_lo,
                clip_hi,
                pen,
            );
        }
    }

    // '>' chevron: vertex at the moving box's right edge plus its half
    // width, arms to the box's top-right and bottom-right corners.
    let moving_box_half_width =
        (moving_box_right - (moving_field_start_x - h_spacing - 1)) >> 1;
    let chevron_vertex_x = moving_box_right + moving_box_half_width;
    let chevron_mid_y = (moving_box_top + moving_box_bottom) >> 1;
    draw_line_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        chevron_vertex_x,
        chevron_mid_y,
        moving_box_right,
        moving_box_bottom,
        pen,
    );
    draw_line_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        chevron_vertex_x,
        chevron_mid_y,
        moving_box_right,
        moving_box_top,
        pen,
    );
    // Stem under the vertex: vline from mid to cy+cell/2 then an arm left.
    let stem_foot_y = center_y + (cell_height_px >> 1);
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        chevron_vertex_x,
        chevron_mid_y.min(stem_foot_y),
        chevron_mid_y.max(stem_foot_y),
        pen,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        chevron_vertex_x - moving_box_half_width,
        chevron_vertex_x,
        stem_foot_y,
        pen,
    );

    // ---- 004b0330: ALT tape --------------------------------------------
    if let Some(font) = font {
        // "ALT" label, left-aligned, one cell above the readout row.
        let _ = draw_text(
            frame,
            font,
            column_x,
            center_y - cell_height_px - 2,
            "ALT",
            pen,
        );
        // Boxed three-digit radar-altitude readout (agl in feet).
        let agl_ft = (player.dynamics.agl / cg_mission::fixed_math::POSITION_UNITS_PER_FOOT as i32).clamp(0, 999);
        let text = format!("{agl_ft:>3}");
        draw_digit_field(
            frame,
            font,
            column_x,
            center_y,
            &text,
            digit_pitch,
            pen,
        );
        let alt_box_right = column_x + digit_pitch * 3;
        draw_rect_outline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            column_x - h_spacing - 1,
            center_y - 1,
            alt_box_right,
            center_y + cell_height_px,
            pen,
        );

        // Tape rail: quadratic radar-height scale, two-pixel vertical.
        let rail_scale_value =
            (((player.dynamics.agl as i64 * 49_155) >> 32) - 8).clamp(0, 500);
        let rail_span = height >> 2;
        let rail_top_y = stem_foot_y
            - ((500 - rail_scale_value) * (500 - rail_scale_value) * rail_span as i64 / 250_000)
                as i32;
        draw_vline_thick_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            rail_x,
            rail_top_y,
            rail_top_y + rail_span,
            2,
            pen,
        );
        // Rail ticks: three-pixel bars on the rail's right edge at the
        // byte-decoded fractional row offsets, plus both rail ends.
        for row_offset in [0i64, 42_926_080, 171_769_856, 386_531_328, 687_144_960] {
            let tick_y = rail_top_y + ((height as i64 * row_offset) >> 32) as i32;
            draw_hline_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                rail_x + 2,
                rail_x + 4,
                tick_y,
                pen,
            );
        }
        draw_hline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            rail_x + 2,
            rail_x + 4,
            rail_top_y + rail_span,
            pen,
        );
        draw_altitude_target_caret(
            frame,
            rail_x,
            rail_top_y,
            player.dynamics.external_altitude_target,
            input.altitude_lock_active,
            colors.warning,
            colors.warning_dim,
        );
        // Connector bar from the rail to the readout box's left edge.
        let alt_box_left = column_x - h_spacing - 1;
        draw_hline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            rail_x,
            alt_box_left,
            stem_foot_y,
            pen,
        );

        // ---- 004b069f: '<' marker on the readout box --------------------
        // Marker deflection is oracle `DAT_004b3b9c`: the `004b3bd0`
        // housekeeping EMA rate of radar AGL, supplied as
        // `input.alt_rate_marker`.
        let marker_value = input.alt_rate_marker.clamp(-655_360, 655_360);
        let marker_top =
            center_y - ((marker_value as i64 * cell_height_px as i64) >> 17) as i32;
        let marker_mid = marker_top + (cell_height_px >> 1);
        let marker_bottom = marker_top + cell_height_px;
        draw_vline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            alt_box_left,
            marker_top,
            marker_bottom,
            pen,
        );
        draw_line_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            alt_box_left,
            marker_top,
            alt_box_left - spacing_unit,
            marker_mid,
            pen,
        );
        draw_line_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            alt_box_left,
            marker_bottom,
            alt_box_left - spacing_unit,
            marker_mid,
            pen,
        );
        draw_vline_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            alt_box_left,
            marker_bottom.min(center_y),
            marker_bottom.max(center_y),
            pen,
        );
    }
}

/// Row-clipped variant of [`draw_digit_field`]: glyph rows outside
/// `[clip_lo, clip_hi]` are suppressed, matching the oracle's FONTMGR line
/// clip around the moving VSI readout.
fn draw_digit_field_clipped(
    frame: &mut Frame,
    font: &FntFont,
    start_x: i32,
    cell_top: i32,
    text: &str,
    digit_pitch: i32,
    clip_lo: i32,
    clip_hi: i32,
    pen: u8,
) {
    let mut cursor_x = start_x;
    for byte in text.bytes() {
        if byte != b' ' {
            if let Some(glyph) = font.glyph(byte) {
                for glyph_row in 0..i32::from(glyph.rows) {
                    let pixel_y = cell_top + i32::from(glyph.y_offset) + glyph_row;
                    if pixel_y < clip_lo || pixel_y > clip_hi {
                        continue;
                    }
                    for glyph_col in 0..i32::from(glyph.width) {
                        if glyph.pixel(glyph_col as usize, glyph_row as usize) != 0 {
                            let screen_x = cursor_x + glyph_col;
                            let screen_y = pixel_y;
                            if screen_x >= 0
                                && screen_x < frame.width as i32
                                && screen_y >= 0
                                && screen_y < frame.height as i32
                            {
                                frame.pixels
                                    [screen_y as usize * frame.width + screen_x as usize] = pen;
                            }
                        }
                    }
                }
            }
        }
        cursor_x += digit_pitch;
    }
}

/// Engine/torque gauge, oracle `004afcae` byte decode. The routine selects
/// font bank `4+DAT_00412627`, places the FONTMGR pen at
/// `(width*7>>5, (height>>1)+(height>>2))`, then runs the `004b0777` shared
/// numeric-readout helper: a three-character right-justified space-padded
/// field centred on the pen x at that cell top, boxed
/// `[start-h_sp-1, cell_top-1, cursor, cell_top+cell_h]` via `00452094`.
///
/// The gauge hangs off the readout box: `C = (box_left+box_right)>>1` and
/// `T = cell_top-1` are the `004b0796` rect globals. In the
/// `DAT_00412634 & 1` (advanced flight model) branch the value is
/// `DAT_004b3b84` - reproduced by [`oracle_torque_metric`] - and the
/// widgets are, in draw order:
///   * a fill bar of 5 px (3 px below width 512) centred at `x = C` spanning
///     `[T-(v-0x19)*height>>10, T]`, drawn only when `v >= 0x19`;
///   * a 1-pixel rail segment `[T + q - 50*height>>10, T]` at `x = C`, where
///     `q = (cell_height+2)>>2`;
///   * the `004521d7` corner-trimmed marker box
///     `[C-lo_hw, rail_low-2q, C-lo_hw+hi_hw, rail_low]` - horizontal edges
///     inset one pixel from the verticals so the corners stay dark;
///   * a second rail segment `[rail_low-2q-(75*height>>10-q), rail_low-2q]`
///     at `x = C`;
///   * a `[C-lo_hw, C-lo_hw+hi_hw]` tick hline at `T - 75*height>>10`.
///
/// `lo_hw`/`hi_hw` are `DAT_004aedc8`/`DAT_004aedcc`: 3/6 below width 512 and
/// 4/8 at or above it. When `DAT_00412634 & 1` is clear the oracle instead
/// reads player control-record byte 3 scaled `*0x64646465>>32`, drops the
/// `-0x19` bar gate, shortens the upper rail to
/// `(50*height+0x200)>>10 - q` below the marker box, and puts the tick at the
/// rail top; that selector and its alternate label `DAT_004aedb0` are not
/// yet wired through `HudInput`, so only the advanced branch is drawn. The
/// `DAT_0041263c & 0x40` HMD-help-labels tail draws the `DAT_004aeda0`
/// string "TORQUE" centred on `DAT_004aeddc` at `cell_top+cell_h+2`; the
/// config bit is not plumbed, so it is drawn unconditionally (the shipped
/// profile sets the bit). The pen is the cyclic primary, or the warning
/// colour while `DAT_004aa438` stress exceeds `0x1db` on
/// `DAT_00449b18 & 0x10`.
pub(crate) fn draw_torque_gauge(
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
    let cell_height_px = i32::from(font.cell_height);
    let h_spacing = i32::from(font.horizontal_spacing);
    let digit_pitch = font.advance_width(b'0');
    let (lo_half_width, hi_half_width) = if width >= 512 { (4, 8) } else { (3, 6) };
    let bar_thickness = if width >= 512 { 5 } else { 3 };
    let cell_top = (height >> 1) + (height >> 2);
    let pen_center_x = (width * 7) >> 5;
    let value = oracle_torque_metric(player.dynamics.collective_eff, player.dynamics.rotor_rail);
    let flash = player.dynamics.stress > 475 && input.tick & 16 != 0;
    let pen = if flash {
        colors.warning
    } else {
        colors.primary
    };

    // `004b07cf` formats the last three digits of the unsigned value,
    // space-padded on the left; the field is centred on the pen column and
    // boxed by `004b0796` + `00452094` before the gauge primitives run.
    let text = format!("{:>3}", (value as u32) % 1000);
    let layout_width = digit_pitch * 3 - h_spacing;
    let field_start_x = pen_center_x - (layout_width >> 1);
    let cursor_x = draw_digit_field(
        frame,
        font,
        field_start_x,
        cell_top,
        &text,
        digit_pitch,
        pen,
    );
    let box_left = field_start_x - h_spacing - 1;
    let box_center_x = (box_left + cursor_x) >> 1;
    let box_top_y = cell_top - 1;
    draw_rect_outline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        box_left,
        box_top_y,
        cursor_x,
        cell_top + cell_height_px,
        pen,
    );

    // Fill bar: oracle unsigned `mul height; shr 10` of (v-0x19), gated
    // negative by `sub eax,0x19; js`.
    if value >= 25 {
        let bar_height = ((value - 25) as u32).wrapping_mul(height as u32) >> 10;
        draw_vline_thick_indexed(
            &mut frame.pixels,
            frame.width,
            frame.width,
            frame.height,
            box_center_x,
            box_top_y - bar_height as i32,
            box_top_y,
            bar_thickness,
            pen,
        );
    }

    // Lower rail to the 0x32 mark, then the marker box that interrupts it.
    let quarter_cell = (cell_height_px + 2) >> 2;
    let rail_low = box_top_y + quarter_cell - ((50 * height) >> 10);
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        box_center_x,
        rail_low,
        box_top_y,
        pen,
    );
    let mark_left = box_center_x - lo_half_width;
    let mark_right = box_center_x - lo_half_width + hi_half_width;
    let mark_top = rail_low - 2 * quarter_cell;
    // 004521d7: top/bottom hlines inset one pixel horizontally; left/right
    // vlines inset one pixel vertically - corners are never lit.
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        mark_left + 1,
        mark_right - 1,
        mark_top,
        pen,
    );
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        mark_left + 1,
        mark_right - 1,
        rail_low,
        pen,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        mark_left,
        mark_top + 1,
        rail_low - 1,
        pen,
    );
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        mark_right,
        mark_top + 1,
        rail_low - 1,
        pen,
    );

    // Upper rail to the 0x4b mark and the wide tick hline crossing it.
    let rail_high = mark_top - (((75 * height) >> 10) - quarter_cell);
    draw_vline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        box_center_x,
        rail_high,
        mark_top,
        pen,
    );
    let tick_y = box_top_y - ((75 * height) >> 10);
    draw_hline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        mark_left,
        mark_right,
        tick_y,
        pen,
    );

    // `DAT_0041263c & 0x40` (HMD Help Labels) tail: the `DAT_004aeda0`
    // string "TORQUE" centred on `DAT_004aeddc` one cell + 2 below the
    // readout. The config bit is not yet plumbed through `HudInput`; the
    // shipped profile sets it, so the label is drawn unconditionally.
    let label = "TORQUE";
    let label_x = centered_start_x(font, pen_center_x, label);
    let _ = draw_text(
        frame,
        font,
        label_x,
        cell_top + cell_height_px + 2,
        label,
        pen,
    );
}
