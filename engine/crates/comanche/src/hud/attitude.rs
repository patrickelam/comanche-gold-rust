use super::*;

/// Pitch ladder, oracle `004afb10` byte decode. The routine seeds a
/// `00425aa0` record at `004aede4` with lateral `+0xc = -0x1000000`,
/// depth `+0x10 = 0x1000000`, vertical `+0x14 = 0` and sweeps the lateral
/// parameter upward in `0x155555` twelfths over twelve loop indices,
/// projecting each step and drawing the `00452240` clipped DDA line
/// between consecutive projected endpoints in the cyclic primary pen.
/// Indices 5/7/8 skip the draw with a `0x2aaaaa` advance and index 6 with
/// `0x3fffff`, so the eight drawn segments are the lateral spans
/// ±[0x4167..0x5000]/0x10000-step pairs - in normalized terms
/// ±(0.4167–0.5), ±(0.5833–0.6667), ±(0.75–0.8333), ±(0.9167–1.0) - riding
/// the pitch displacement and roll shears at eye level.
pub(crate) fn draw_pitch_ladder(frame: &mut Frame, colors: HudColors, input: &HudInput<'_>) {
    let Some(project) = input.project_rotated else {
        return;
    };
    let depth: i32 = 1 << 24;
    let lateral_step = depth / 12;
    let mut lateral: i32 = -depth;
    let mut remaining_steps = 12u32;
    while remaining_steps != 0 {
        match remaining_steps {
            6 => {
                lateral = lateral.wrapping_add(depth / 4 - 1);
                remaining_steps -= 1;
                continue;
            }
            5 | 7 | 8 => {
                lateral = lateral.wrapping_add(depth / 6);
                remaining_steps -= 1;
                continue;
            }
            _ => {}
        }
        let segment_start = project(lateral, depth, 0);
        lateral = lateral.wrapping_add(lateral_step);
        let segment_end = project(lateral, depth, 0);
        if let (Some((start_x, start_y)), Some((end_x, end_y))) = (segment_start, segment_end) {
            draw_oracle_dda_line_indexed(
                &mut frame.pixels,
                frame.width,
                frame.width,
                frame.height,
                start_x,
                start_y,
                end_x,
                end_y,
                colors.primary,
            );
        }
        lateral = lateral.wrapping_add(lateral_step);
        remaining_steps -= 1;
    }
}
