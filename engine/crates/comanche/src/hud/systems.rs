use super::*;

/// Oracle trigger TEXT/RMxx message origin. Message setup `004b0e79` is
/// outside the per-frame HMD cascade: it selects centered layout mode,
/// places the pen at horizontal center, and initializes the glyph-cell top
/// row as `clip_bottom - cell_height - 1` where `clip_bottom` is
/// `frame_height - 1`. The measuring pass in `00413312` then centers by
/// subtracting half the layout width from that center pen. Message drawing
/// at `004b0fce` uses this state directly for the first line and moves the
/// pen upward for successive lines. The `004b0e2b` cascade pass is a separate
/// right-aligned top-line status writer, not this bottom message position.
pub fn mission_message_origin(
    frame_width: i32,
    frame_height: i32,
    font: &FntFont,
    text: &str,
) -> (i32, i32) {
    let cursor_advance = measure_text(font, 0, 0, text).max_x;
    // The oracle measuring loop adds `glyph_width + horizontal_spacing` for
    // every byte, then subtracts one trailing spacing count before returning
    // EBP (0041301d-00413025). The shared text measurer retains that final
    // advance because it reports a cursor position rather than layout width.
    let layout_width = if cursor_advance == 0 {
        0
    } else {
        cursor_advance - i32::from(font.horizontal_spacing)
    };
    let origin_x = (frame_width >> 1) - (layout_width >> 1);
    let origin_y = frame_height - i32::from(font.cell_height) - 2;
    (origin_x, origin_y)
}

/// Draw one trigger TEXT/RMxx message in the oracle cockpit position using
/// the resolution-selected FNT font. The input string bytes are passed
/// directly to the FNT renderer; pipe escapes remain font-layout opcodes.
/// `lines_up` raises the line by that many font line advances: the oracle
/// debrief render (`004b0e79`) draws the mission-end banner on this same
/// bottom row and then moves the pen upward one line per additional message
/// line, so a bottom message concurrent with the banner stacks above it
/// rather than overlapping.
pub fn draw_mission_message(
    frame: &mut Frame,
    font: &FntFont,
    text: &str,
    pen: u8,
    lines_up: i32,
) {
    let (origin_x, origin_y) =
        mission_message_origin(frame.width as i32, frame.height as i32, font, text);
    let _ = draw_text(
        frame,
        font,
        origin_x,
        origin_y - lines_up * font.line_advance(),
        text,
        pen,
    );
}

// ---------------------------------------------------------------------------
// Mission-target status readout (oracle 004af141)
// ---------------------------------------------------------------------------

/// Printable expansion of the `_HMD` single-player score/status line. The
/// menu resource is exactly `TARGETS |#a0`. In FONTMGR's numeric escape,
/// operand `a` selects stat slot DAT_0041259c and trailing width digit zero
/// selects the variable-width ten-digit form whose leading positions are
/// undefined glyph 0x1e - visually no padding. The oracle conversion uses
/// unsigned dword division, so negative internal values wrap for display.
pub fn targets_remaining_line(targets_remaining: i32) -> String {
    format!("TARGETS {}", targets_remaining as u32)
}

/// Oracle 004af141 geometry for the single-player target line. The routine
/// seeds centered mode at x=7/8 screen width and
/// y=height-2*font_cell-height/4. It then makes three status-string calls
/// before the TARGETS/KILLS/DEATHS call; every one of those strings is
/// carriage-return terminated, including the blank-line substitute at
/// 004aee60, so the target line begins three font line advances lower.
///
/// The returned y is the glyph-cell top. The byte chain adds the font's
/// baseline byte to the state row and subtracts the same byte when forming
/// the framebuffer address, making the external input row the cell top.
pub fn targets_remaining_origin(
    frame_width: i32,
    frame_height: i32,
    font: &FntFont,
    status_text: &str,
) -> (i32, i32) {
    let center_x = frame_width - (frame_width >> 3);
    let initial_y = frame_height - 2 * i32::from(font.cell_height) - (frame_height >> 2);
    let origin_y = initial_y + 3 * font.line_advance();
    let measured = measure_text(font, 0, 0, status_text).max_x;
    // The oracle measuring pass subtracts the trailing horizontal-spacing
    // count once before justification when the line is nonempty.
    let layout_width = if measured == 0 {
        0
    } else {
        measured - i32::from(font.horizontal_spacing)
    };
    (center_x - (layout_width >> 1), origin_y)
}

/// Status-line inputs for the three calls above TARGETS in oracle
/// `004af141`. Line 1 draws `DAT_004aed58` ("MALFUNCTION") when any of the
/// `DAT_004aa4xx[player]` health counters drops below its threshold - those
/// counters are not yet modeled, so that line is never emitted. Lines 2 and
/// 3 select between a blank-line substitute (`004aee60`) and a status
/// string; a blank call still consumes one `line_advance`.
#[derive(Debug, Clone, Copy)]
pub struct StatusLineInput {
    /// Stores/bay rail `DAT_00490d80[player]`; at `>= 0x40000000` the
    /// second line is `DAT_004aed68` "BAY".
    pub bay_rail: u32,
    /// Gear rail `DAT_00492d80[player]`; at `>= 0x50000000` the third line
    /// is `DAT_004aed6c` "GEAR".
    pub gear_rail: u32,
    /// Oracle gate field for the `GEAR UP` advisory (`< 0x17fffa`); the
    /// caller currently supplies `player.hull` pending byte-level
    /// confirmation of which `004aa***` slot the status stream tests.
    pub gear_damage: i64,
    /// Octant horizontal speed magnitude (`max + 5/16 min`) used by the
    /// `GEAR UP` gate `<= 0x2ff8`.
    pub horizontal_speed: i64,
}

/// Octant horizontal-speed magnitude shared by `oracle_groundspeed`'s input
/// and the `004af141` `GEAR UP` gate: `max(|vx|,|vz|) + 5/16 min`.
pub fn octant_speed_magnitude(vx: i64, vz: i64) -> i64 {
    let abs_x = vx.unsigned_abs();
    let abs_z = vz.unsigned_abs();
    let (minor_axis, major_axis) = if abs_x < abs_z {
        (abs_x, abs_z)
    } else {
        (abs_z, abs_x)
    };
    (major_axis + ((minor_axis * 5) >> 4)) as i64
}

/// Draw the single-player lower-right status cluster, oracle `004af141`.
/// FONTMGR is seeded centered at `x=7/8 width`,
/// `y=height-2*cell-height/4` (cell-top semantics) and each call consumes
/// one `line_advance`, so the emitted strings are:
///
///   * y0: blank substitute (MALFUNCTION unwired)
///   * y0+adv: "BAY" when the bay rail is open
///   * y0+2*adv: "GEAR" at full deployment, else "GEAR UP" when slow and
///     undamaged
///   * y0+3*adv: "TARGETS |#a0"
///
/// The color byte is reset to the cyclic primary pen before the TARGETS
/// call; the status strings draw in the same primary pen.
///
/// Melee multiplayer (`DAT_00436221 == 1` in oracle `004af141`) replaces
/// the TARGETS call with two further status-string calls: the KILLS record
/// at `y0+3*adv` carrying the local slot's player-on-player kill count
/// (`DAT_0043a750`) and the DEATHS record one advance lower carrying
/// `DAT_0043a778`. Both use the same `|#a0` unpadded unsigned-dword
/// conversion. Co-op multiplayer keeps the TARGETS line because the oracle
/// branch tests the melee byte exactly.
pub fn draw_targets_remaining_status(
    frame: &mut Frame,
    font: &FntFont,
    colors: HudColors,
    targets_remaining: i32,
    status: StatusLineInput,
    melee_score: Option<(u32, u32)>,
) {
    let center_x = frame.width as i32 - (frame.width as i32 >> 3);
    let initial_y =
        frame.height as i32 - 2 * i32::from(font.cell_height) - (frame.height as i32 >> 2);
    let line_advance = font.line_advance();
    if status.bay_rail >= 1 << 30 {
        let _ = draw_text(
            frame,
            font,
            centered_start_x(font, center_x, "BAY"),
            initial_y + line_advance,
            "BAY",
            colors.primary,
        );
    }
    let gear_label = if status.gear_rail >= 5 << 28 {
        Some("GEAR")
    } else if status.gear_damage < 1_572_858 && status.horizontal_speed <= 12_280 {
        // `DAT_004aed80` carries a `|^=0r` FONTMGR control prefix whose
        // flash/priority escape is not yet modeled.
        Some("GEAR UP")
    } else {
        None
    };
    if let Some(label) = gear_label {
        let _ = draw_text(
            frame,
            font,
            centered_start_x(font, center_x, label),
            initial_y + 2 * line_advance,
            label,
            colors.primary,
        );
    }
    if let Some((kills, deaths)) = melee_score {
        // Oracle melee branch: KILLS occupies the fourth status slot and
        // DEATHS consumes one further line advance below it, both centered
        // on the same 7/8-width pen with the layout width rule the TARGETS
        // line uses.
        let lines = [format!("KILLS {kills}"), format!("DEATHS {deaths}")];
        for (slot, line) in lines.iter().enumerate() {
            let measured = measure_text(font, 0, 0, line).max_x;
            let layout_width = if measured == 0 {
                0
            } else {
                measured - i32::from(font.horizontal_spacing)
            };
            let x = center_x - (layout_width >> 1);
            let y = initial_y + (3 + slot as i32) * line_advance;
            let _ = draw_text(frame, font, x, y, line, colors.primary);
        }
        return;
    }
    let status_line = targets_remaining_line(targets_remaining);
    let (origin_x, origin_y) =
        targets_remaining_origin(frame.width as i32, frame.height as i32, font, &status_line);
    let _ = draw_text(frame, font, origin_x, origin_y, &status_line, colors.primary);
}

/// Host-extension rocket burst-mode readout (non-oracle enhancement
/// overlay). Draws one centered line in the first row of the `004af141`
/// status cluster - the slot the oracle reserves for the MALFUNCTION line,
/// whose health counters are not modeled and which therefore never emits -
/// so the active preset sits directly above the BAY and GEAR advisories
/// without shifting any oracle row. If the malfunction stream is ever
/// wired, the two writers share this row and the placement must be
/// revisited. The caller suppresses the readout entirely at the stock 1x
/// preset, keeping the retail HUD clean.
pub fn draw_rocket_burst_status(frame: &mut Frame, font: &FntFont, colors: HudColors, label: &str) {
    let center_x = frame.width as i32 - (frame.width as i32 >> 3);
    let initial_y =
        frame.height as i32 - 2 * i32::from(font.cell_height) - (frame.height as i32 >> 2);
    let measured = measure_text(font, 0, 0, label).max_x;
    let layout_width = if measured == 0 {
        0
    } else {
        measured - i32::from(font.horizontal_spacing)
    };
    let _ = draw_text(
        frame,
        font,
        center_x - (layout_width >> 1),
        initial_y,
        label,
        colors.primary,
    );
}

/// Mission-clock text held in the oracle `004aee62` status buffer: a
/// `MTC HH:MM:SS` line derived from the 60 Hz mission tick. The mission-side
/// writer is not modeled; the line is formatted here from `input.tick`.
pub fn mission_clock_line(tick: i64) -> String {
    let total = (tick / 60).max(0);
    format!(
        "MTC {:02}:{:02}:{:02}",
        total / 3600,
        (total / 60) % 60,
        total % 60
    )
}

/// Oracle `004b0e2b` right-aligned top status line, spec §9.1. Layout mode 0
/// right-aligns the line's layout width - cursor advance less one trailing
/// horizontal-spacing count, the same rule `targets_remaining_origin`
/// documents - against a right clipping edge of
/// `pitch - ((pitch + 0x20) >> 6)`. The top row is that same margin.
pub(crate) fn draw_mission_status_line(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let Some(font) = font else { return };
    let margin = (frame.width as i32 + 32) >> 6;
    let status_line = mission_clock_line(input.tick);
    let measured = measure_text(font, 0, 0, &status_line).max_x;
    let layout_width = if measured == 0 {
        0
    } else {
        measured - i32::from(font.horizontal_spacing)
    };
    let text_x = frame.width as i32 - margin - layout_width;
    let _ = draw_text(frame, font, text_x, margin, &status_line, colors.primary);
}

const SMALL_TEXT_ALTITUDE_SCALE: i64 = 4_423;

/// Top-left small text gauge, spec §9 detail-2 widget: the
/// margin-keyed numeric-readout shell (spec §5.3) boxing a five-cell
/// altitude field, with the active waypoint name drawn a double spacing
/// past the box edge. The readout scale alt/0x1147 is fitted to oracle
/// framebuffer dumps (alt 11250453 -> "2543", 11904015 -> "2691"); it is not
/// the 0x15555 object-unit foot scale. Its oracle routine is not yet
/// attributed - oracle `004b0330` is the bottom-left ALT tape documented
/// in spec §9.3, not this widget.
pub(crate) fn draw_small_text_gauge(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let Some(font) = font else { return };
    let margin = (frame.width as i32 + 32) >> 6;
    let cell_top = margin;
    let text = format_oracle_count(input.player.alt / SMALL_TEXT_ALTITUDE_SCALE, 5);
    let cursor_x = draw_text(frame, font, margin, cell_top, &text, colors.primary)
        .map(|cursor| cursor.x)
        .unwrap_or(margin);
    draw_rect_outline_indexed(
        &mut frame.pixels,
        frame.width,
        frame.width,
        frame.height,
        margin - i32::from(font.horizontal_spacing) - 1,
        cell_top - 1,
        cursor_x,
        cell_top + i32::from(font.cell_height),
        colors.primary,
    );
    if let Some(name) = input.waypoint_name {
        // The name line opens three glyph spacings past the field cursor:
        // fitted to oracle dumps (box right edge x45, name text start x51).
        let name_x = cursor_x + 3 * i32::from(font.horizontal_spacing);
        let _ = draw_text(frame, font, name_x, cell_top, name, colors.primary);
    }
}
