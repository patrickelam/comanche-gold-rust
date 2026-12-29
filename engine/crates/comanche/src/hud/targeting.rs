use super::*;

// ---------------------------------------------------------------------------
// Target designation box (hud-geometry-spec §3/§4, oracle 004b0c4c/004b16cc)
// ---------------------------------------------------------------------------

/// TD-box nominal half sizes, spec §3.2: `(width+0x20)>>6` horizontally and
/// `(pitch+0x20)>>6` vertically, where the vertical axis uses the framebuffer
/// pitch/stride rather than logical height. In the indexed 8-bit framebuffer
/// pitch equals width; at 640×480 both half sizes are 10 and the inclusive
/// box is 21×21.
pub fn td_box_half_sizes(screen_width: i32, framebuffer_pitch: i32) -> (i32, i32) {
    ((screen_width + 32) >> 6, (framebuffer_pitch + 32) >> 6)
}

/// TD-box clip margins, spec §3.3: `(width+0x20)>>7` / `(pitch+0x20)>>7`.
pub fn td_box_margin_halves(screen_width: i32, framebuffer_pitch: i32) -> (i32, i32) {
    ((screen_width + 32) >> 7, (framebuffer_pitch + 32) >> 7)
}

/// Byte-behaviour TD-box clip, spec §3.3. Each violating edge is set to the
/// clip edge and the opposite edge shifted by the same amount, initially
/// preserving box size. When any clipping occurred the box is then shrunk
/// inward by the half margins on every side - a deliberate second shrink.
pub fn clip_td_box(
    mut left: i32,
    mut top: i32,
    mut right: i32,
    mut bottom: i32,
    clip_left: i32,
    clip_top: i32,
    clip_right: i32,
    clip_bottom: i32,
    margin_x: i32,
    margin_y: i32,
) -> (i32, i32, i32, i32) {
    let mut clip_count = 0;
    if left < clip_left {
        let edge_shift = clip_left - left;
        left = clip_left;
        right += edge_shift;
        clip_count += 1;
    }
    if right > clip_right {
        let edge_shift = right - clip_right;
        right = clip_right;
        left -= edge_shift;
        clip_count += 1;
    }
    if top < clip_top {
        let edge_shift = clip_top - top;
        top = clip_top;
        bottom += edge_shift;
        clip_count += 1;
    }
    if bottom > clip_bottom {
        let edge_shift = bottom - clip_bottom;
        bottom = clip_bottom;
        top -= edge_shift;
        clip_count += 1;
    }
    if clip_count > 0 {
        left += margin_x;
        right -= margin_x;
        top += margin_y;
        bottom -= margin_y;
    }
    (left, top, right, bottom)
}

/// Memory-target corner tick marker, spec §3.1: four two-pixel-wide vertical
/// corner ticks (two rows each) at the box corners. Not a full rectangle.
pub fn draw_memory_target_marker(
    frame: &mut Frame,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    pen: u8,
) {
    let (frame_width, frame_height) = (frame.width, frame.height);
    for tick_x in [left, right] {
        for tick_y in [top, bottom - 1] {
            // Two-pixel width comes from the oracle's duplicated color byte
            // written as a word.
            draw_vline_thick_indexed(
                &mut frame.pixels,
                frame_width,
                frame_width,
                frame_height,
                tick_x,
                tick_y,
                tick_y + 1,
                2,
                pen,
            );
        }
    }
}

/// Target-positioned TD box, oracle 004b0c4c + 004b16cc (spec §3/§4). The
/// box style is corner brackets when the weapon/envelope or target-visibility
/// state is clear and a full rectangle otherwise; the inner pass repeats the
/// same primitive one pixel inward in the dark-gray standard colour. There
/// are no cardinal crosshair arms and no centre pixel. The diagonal X cue -
/// restricted to stabilized high-priority enemy targets - and the
/// mission-tracked-unit outer brackets depend on object/team state that is
/// not yet wired into the HUD input; `high_priority_enemy` and
/// `mission_tracked` expose both gates.
fn td_box_clipped_rect(
    frame: &Frame,
    center_x: i32,
    center_y: i32,
) -> (i32, i32, i32, i32) {
    let pitch_px = frame.width as i32; // indexed 8-bit framebuffer: pitch equals width
    let (half_width, half_height) = td_box_half_sizes(frame.width as i32, pitch_px);
    let (margin_x, margin_y) = td_box_margin_halves(frame.width as i32, pitch_px);
    clip_td_box(
        center_x - half_width,
        center_y - half_height,
        center_x + half_width,
        center_y + half_height,
        0,
        0,
        frame.width as i32 - 1,
        frame.height as i32 - 1,
        margin_x,
        margin_y,
    )
}

pub fn draw_td_box(
    frame: &mut Frame,
    colors: HudColors,
    center_x: i32,
    center_y: i32,
    in_envelope_or_visible: bool,
    high_priority_enemy: bool,
    mission_tracked: bool,
) {
    let (frame_width, frame_height) = (frame.width, frame.height);
    let (left, top, right, bottom) = td_box_clipped_rect(frame, center_x, center_y);

    // Spec §4.1: corner brackets when the envelope/visibility state is clear,
    // full rectangle otherwise; the second pass repeats the same primitive
    // one pixel inward in dark gray.
    let use_corner_brackets = !in_envelope_or_visible;
    if use_corner_brackets {
        draw_rect_corner_brackets_indexed(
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
        draw_rect_corner_brackets_indexed(
            &mut frame.pixels,
            frame_width,
            frame_width,
            frame_height,
            left + 1,
            top + 1,
            right - 1,
            bottom - 1,
            colors.inset,
        );
    } else {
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
        draw_rect_outline_indexed(
            &mut frame.pixels,
            frame_width,
            frame_width,
            frame_height,
            left + 1,
            top + 1,
            right - 1,
            bottom - 1,
            colors.inset,
        );
    }

    // Spec §4.2: net two-pixel expansion for the overlay passes.
    let (left, top, right, bottom) = (left - 2, top - 2, right + 2, bottom + 2);

    // Spec §4.3: diagonal X through the expanded rectangle only for a
    // stabilized high-priority enemy target. The team-bit and persistence
    // timer gates are folded into the caller's `high_priority_enemy`.
    if high_priority_enemy {
        draw_line_indexed(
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
        draw_line_indexed(
            &mut frame.pixels,
            frame_width,
            frame_width,
            frame_height,
            right,
            top,
            left,
            bottom,
            colors.primary,
        );
    }

    // Spec §4.4: mission-tracked units receive an additional outer
    // corner-bracket rectangle over the expanded rectangle.
    if mission_tracked {
        draw_rect_corner_brackets_indexed(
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
    }
}

/// Locked-target world symbology driver. The memory pass draws small corner
/// ticks at memorized positions before the active TD box; the active target
/// receives the byte-decoded visibility/envelope box style, delayed label,
/// high-priority X, and mission-tracked outer brackets.
pub(crate) fn draw_target_symbol(
    frame: &mut Frame,
    font: Option<&FntFont>,
    colors: HudColors,
    input: &HudInput<'_>,
) {
    let project_target = input.target_project_world.unwrap_or(input.project_world);
    for memory in input.memory_targets.iter().flatten() {
        if let Some((screen_x, screen_y)) =
            project_target(memory.symbol.x, memory.symbol.alt, memory.symbol.z)
        {
            let (left, top, right, bottom) = td_box_clipped_rect(frame, screen_x, screen_y);
            // DAT_004adb40 staged presentation: before the one-based slot
            // threshold is reached the corner ticks still draw, but they use
            // the secondary pen and the label is suppressed.
            let pen = if memory.revealed {
                colors.primary
            } else {
                colors.secondary
            };
            draw_memory_target_marker(frame, left, top, right, bottom, pen);
            if memory.revealed {
                if let (Some(font), Some(label)) = (font, memory.label) {
                    let center_x = (left + right) >> 1;
                    draw_centered_baseline(
                        frame,
                        font,
                        center_x,
                        bottom + i32::from(font.cell_height) + 1,
                        label,
                        pen,
                    );
                }
            }
        }
    }

    let Some(target) = input.target else { return };
    let Some((screen_x, screen_y)) = project_target(target.x, target.alt, target.z)
    else {
        return;
    };
    let visible_and_in_envelope = input.target_visible && input.target_in_envelope;
    let high_priority = input.target_high_priority_enemy && input.target_persistence_elapsed;
    draw_td_box(
        frame,
        colors,
        screen_x,
        screen_y,
        visible_and_in_envelope,
        high_priority,
        input.target_mission_tracked,
    );
    if input.target_persistence_elapsed {
        if let (Some(font), Some(label)) = (font, input.target_label) {
            let (_, _, box_right, box_bottom) = td_box_clipped_rect(frame, screen_x, screen_y);
            let (_, _, box_left, _) = td_box_clipped_rect(frame, screen_x, screen_y);
            let center_x = (box_left + box_right) >> 1;
            // Oracle input text_y is bottom+1 in FONTMGR's baseline-oriented
            // string state. Preserve that ordering with the bitmap baseline
            // representation used by the rest of the HUD.
            draw_centered_baseline(
                frame,
                font,
                center_x,
                box_bottom + i32::from(font.cell_height) + 1,
                label,
                colors.primary,
            );
        }
    }
}
