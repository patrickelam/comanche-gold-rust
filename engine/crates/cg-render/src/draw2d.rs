//! Indexed-color 2D vector primitives used by cockpit/HUD overlays.
//!
//! Coordinates are framebuffer pixels. Rectangle and line endpoints are
//! inclusive, matching the oracle's `x0/x1/y0/y1` drawing-register contract.
//! Dotted primitives use the oracle line family's 4-on/4-off cadence, with
//! the pattern phase anchored at the first endpoint.

const OUT_LEFT: u8 = 1;
const OUT_RIGHT: u8 = 2;
const OUT_BOTTOM: u8 = 4;
const OUT_TOP: u8 = 8;

#[inline]
fn put_pixel(pixels: &mut [u8], stride: usize, width: usize, height: usize, x: i32, y: i32, pen: u8) {
    if x < 0 || y < 0 || x as usize >= width || y as usize >= height {
        return;
    }
    let at = y as usize * stride + x as usize;
    if at < pixels.len() {
        pixels[at] = pen;
    }
}

/// Plot one pixel in an indexed-color framebuffer.
pub fn plot_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    pen: u8,
) {
    put_pixel(pixels, stride, width, height, x, y, pen);
}

#[inline]
fn region_code(x: i32, y: i32, max_x: i32, max_y: i32) -> u8 {
    let mut code = 0;
    if x < 0 {
        code |= OUT_LEFT;
    } else if x > max_x {
        code |= OUT_RIGHT;
    }
    if y < 0 {
        code |= OUT_TOP;
    } else if y > max_y {
        code |= OUT_BOTTOM;
    }
    code
}

/// Cohen-Sutherland clip of the inclusive segment endpoints to the framebuffer.
/// Returns `None` when the segment is wholly outside.
pub fn clip_line(
    width: usize,
    height: usize,
    mut x0: i32,
    mut y0: i32,
    mut x1: i32,
    mut y1: i32,
) -> Option<(i32, i32, i32, i32)> {
    if width == 0 || height == 0 {
        return None;
    }
    let max_x = width as i32 - 1;
    let max_y = height as i32 - 1;
    let mut c0 = region_code(x0, y0, max_x, max_y);
    let mut c1 = region_code(x1, y1, max_x, max_y);
    loop {
        if c0 | c1 == 0 {
            return Some((x0, y0, x1, y1));
        }
        if c0 & c1 != 0 {
            return None;
        }
        let out = if c0 != 0 { c0 } else { c1 };
        // 64-bit intermediates keep steep-line intersections exact after
        // truncation toward the clipping edge; endpoints are small screen
        // coordinates, but callers may pass far-projected world positions.
        let (x, y) = if out & OUT_BOTTOM != 0 {
            let x = x0 as i64 + (x1 as i64 - x0 as i64) * (max_y as i64 - y0 as i64) / (y1 as i64 - y0 as i64);
            (x as i32, max_y)
        } else if out & OUT_TOP != 0 {
            let x = x0 as i64 + (x1 as i64 - x0 as i64) * (0i64 - y0 as i64) / (y1 as i64 - y0 as i64);
            (x as i32, 0)
        } else if out & OUT_RIGHT != 0 {
            let y = y0 as i64 + (y1 as i64 - y0 as i64) * (max_x as i64 - x0 as i64) / (x1 as i64 - x0 as i64);
            (max_x, y as i32)
        } else {
            let y = y0 as i64 + (y1 as i64 - y0 as i64) * (0i64 - x0 as i64) / (x1 as i64 - x0 as i64);
            (0, y as i32)
        };
        if out == c0 {
            x0 = x;
            y0 = y;
            c0 = region_code(x0, y0, max_x, max_y);
        } else {
            x1 = x;
            y1 = y;
            c1 = region_code(x1, y1, max_x, max_y);
        }
    }
}

fn draw_clipped_bresenham(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
    dotted: bool,
) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let (mut x, mut y) = (x0, y0);
    let mut step = 0i32;
    loop {
        // Four pixels on, four off. The phase is endpoint-anchored so
        // rectangle borders meet predictably at corners.
        if !dotted || (step & 4) == 0 {
            put_pixel(pixels, stride, width, height, x, y, pen);
        }
        if x == x1 && y == y1 {
            break;
        }
        step += 1;
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// Clipped Bresenham/DDA-style line in one palette index.
pub fn draw_line_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    if let Some((cx0, cy0, cx1, cy1)) = clip_line(width, height, x0, y0, x1, y1) {
        draw_clipped_bresenham(pixels, stride, width, height, cx0, cy0, cx1, cy1, pen, false);
    }
}

/// Clipped dotted line in the oracle's 4-on/4-off cadence.
pub fn draw_line_dotted_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    if let Some((cx0, cy0, cx1, cy1)) = clip_line(width, height, x0, y0, x1, y1) {
        draw_clipped_bresenham(pixels, stride, width, height, cx0, cy0, cx1, cy1, pen, true);
    }
}

/// Retail oracle display aspect correction `DAT_004e4258`: 16.16 fixed
/// point, `(height << 18) / (width * 3)`. It is unity at true 4:3 modes and
/// 0.8333 at the legacy 320×200 logical aspect, where it compensates for the
/// original non-square-pixel physical display.
pub fn oracle_ellipse_aspect_q16(width: usize, height: usize) -> i64 {
    if width == 0 {
        return 1 << 16;
    }
    ((height as i64) << 18) / (width as i64 * 3)
}

/// Presentation display aspect for ellipse drawing in the modern
/// square-pixel framebuffer. This is unity at every resolution; the retail
/// non-square-pixel correction remains available through
/// [`oracle_ellipse_aspect_q16`] for oracle-validation probes.
pub fn presentation_ellipse_aspect_q16(width: usize, height: usize) -> i64 {
    i64::from(crate::camera::aspect_y(width as i64, height as i64))
}

/// Four-symmetric midpoint-ellipse outline in one palette index, the
/// independent-Rust port of oracle routine 004ad730. `radius_x` is the
/// oracle drawing register `DAT_00451850`; the vertical radius is that value
/// multiplied by the live presentation aspect and shifted down from 16.16.
/// Pixels are clipped per point rather than by scanline spans.
pub fn draw_ellipse_oracle_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    center_x: i32,
    center_y: i32,
    radius_x: i32,
    pen: u8,
) {
    draw_ellipse_oracle_aspect_indexed(
        pixels,
        stride,
        width,
        height,
        center_x,
        center_y,
        radius_x,
        presentation_ellipse_aspect_q16(width, height),
        pen,
    );
}

/// Variant of oracle ellipse routine 004ad730 whose caller supplies the exact
/// runtime `DAT_004e4258` value. Most callers use the resolution-derived
/// compatibility wrapper above; byte-decoded consumers that know the active
/// oracle aspect lane use this form directly.
#[allow(clippy::too_many_arguments)]
pub fn draw_ellipse_oracle_aspect_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    center_x: i32,
    center_y: i32,
    radius_x: i32,
    aspect: i64,
    pen: u8,
) {
    if radius_x <= 0 || width == 0 || height == 0 {
        return;
    }
    let radius_y = ((radius_x as i64 * aspect) >> 16).max(0) as i32;
    if radius_y == 0 {
        draw_line_indexed(pixels, stride, width, height, center_x - radius_x, center_y, center_x + radius_x, center_y, pen);
        return;
    }

    // Oracle 004ad730 is a two-region integer ellipse walker with persistent
    // increment variables. Keep its exact update order rather than substituting
    // the more common textbook midpoint recurrence: the decision-variable
    // reset between regions and the plot-before-step first phase are observable
    // in the resulting outline for small radii.
    let rx2 = radius_x as i64 * radius_x as i64;
    let ry2 = radius_y as i64 * radius_y as i64;
    let mut x = 0i64;
    let mut y = radius_y as i64;
    let mut decision = (ry2 - rx2 * radius_y as i64) + (rx2 >> 2);
    let mut vertical_margin = radius_y as i64 * rx2 - (rx2 >> 1);
    let mut x_increment = ry2 * 3;
    let mut y_increment = (1 - radius_y as i64) * rx2 * 2;
    let mut x_error = ry2;
    let x_error_step = ry2;

    let mut plot4 = |x: i64, y: i64| {
        put_pixel(pixels, stride, width, height, center_x + x as i32, center_y + y as i32, pen);
        put_pixel(pixels, stride, width, height, center_x - x as i32, center_y + y as i32, pen);
        put_pixel(pixels, stride, width, height, center_x + x as i32, center_y - y as i32, pen);
        put_pixel(pixels, stride, width, height, center_x - x as i32, center_y - y as i32, pen);
    };

    loop {
        plot4(x, y);
        if vertical_margin < x_error {
            break;
        }
        if decision >= 0 {
            decision += y_increment;
            y_increment += rx2 * 2;
            y -= 1;
            vertical_margin -= rx2;
        }
        decision += x_increment;
        x += 1;
        x_error += x_error_step;
        x_increment += x_error_step * 2;
    }

    if y >= 0 {
        decision = ((x_error_step >> 2)
            + (x + 1) * x_error_step * x
            + (y - 1) * (y - 1) * rx2)
            - rx2 * x_error_step;
        x_increment -= x_error_step;
        y_increment += rx2;
        loop {
            plot4(x, y);
            if decision < 0 {
                decision += x_increment;
                x_increment += x_error_step * 2;
                x += 1;
            }
            decision += y_increment;
            y_increment += rx2 * 2;
            y -= 1;
            if y < 0 {
                break;
            }
        }
    }
}

/// Inclusive horizontal run, clipped to the framebuffer.
pub fn draw_hline_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    x1: i32,
    y: i32,
    pen: u8,
) {
    if y < 0 || y as usize >= height || width == 0 {
        return;
    }
    let (lo, hi) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let lo = lo.max(0);
    let hi = hi.min(width as i32 - 1);
    if lo > hi {
        return;
    }
    let row = y as usize * stride;
    for x in lo..=hi {
        let at = row + x as usize;
        if at < pixels.len() {
            pixels[at] = pen;
        }
    }
}

/// Inclusive vertical run, clipped to the framebuffer.
pub fn draw_vline_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x: i32,
    y0: i32,
    y1: i32,
    pen: u8,
) {
    draw_vline_thick_indexed(pixels, stride, width, height, x, y0, y1, 1, pen);
}

/// Inclusive vertical run with the oracle HUD family's 1/2/3/5-pixel
/// footprints. Even widths extend rightward (`2` is x,x+1); odd widths are
/// centered (`3` is x-1..x+1, `5` is x-2..x+2).
pub fn draw_vline_thick_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x: i32,
    y0: i32,
    y1: i32,
    thickness: i32,
    pen: u8,
) {
    if x < -thickness || x >= width as i32 + thickness || height == 0 || thickness <= 0 {
        return;
    }
    let (lo, hi) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let lo = lo.max(0);
    let hi = hi.min(height as i32 - 1);
    if lo > hi {
        return;
    }
    let left = x - (thickness - 1) / 2;
    for yy in lo..=hi {
        let row = yy as usize * stride;
        for xx in left..left + thickness {
            if xx >= 0 && xx < width as i32 {
                let at = row + xx as usize;
                if at < pixels.len() {
                    pixels[at] = pen;
                }
            }
        }
    }
}

/// Dotted inclusive horizontal run: four pixels drawn, four skipped.
pub fn draw_hline_dotted_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    x1: i32,
    y: i32,
    pen: u8,
) {
    if y < 0 || y as usize >= height {
        return;
    }
    let stepx = if x0 <= x1 { 1 } else { -1 };
    let mut x = x0;
    let mut step = 0i32;
    loop {
        if (step & 4) == 0 {
            put_pixel(pixels, stride, width, height, x, y, pen);
        }
        if x == x1 {
            break;
        }
        x += stepx;
        step += 1;
    }
}

/// Dotted inclusive vertical run: four pixels drawn, four skipped.
pub fn draw_vline_dotted_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x: i32,
    y0: i32,
    y1: i32,
    pen: u8,
) {
    if x < 0 || x as usize >= width {
        return;
    }
    let stepy = if y0 <= y1 { 1 } else { -1 };
    let mut y = y0;
    let mut step = 0i32;
    loop {
        if (step & 4) == 0 {
            put_pixel(pixels, stride, width, height, x, y, pen);
        }
        if y == y1 {
            break;
        }
        y += stepy;
        step += 1;
    }
}

/// Solid rectangle specified by upper-left corner and dimensions.
pub fn fill_rect_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    pen: u8,
) {
    if w <= 0 || h <= 0 || width == 0 || height == 0 {
        return;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x as i64 + w as i64 - 1).min(width as i64 - 1) as i32;
    let y1 = (y as i64 + h as i64 - 1).min(height as i64 - 1) as i32;
    if x0 > x1 || y0 > y1 {
        return;
    }
    for yy in y0..=y1 {
        let row = yy as usize * stride;
        for xx in x0..=x1 {
            let at = row + xx as usize;
            if at < pixels.len() {
                pixels[at] = pen;
            }
        }
    }
}

/// Solid rectangle specified by inclusive edges.
pub fn fill_rect_edges_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    let (xa, xb) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let (ya, yb) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    fill_rect_indexed(pixels, stride, width, height, xa, ya, xb - xa + 1, yb - ya + 1, pen);
}

/// Rectangle outline over inclusive edges.
pub fn draw_rect_outline_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    draw_hline_indexed(pixels, stride, width, height, x0, x1, y0, pen);
    draw_hline_indexed(pixels, stride, width, height, x0, x1, y1, pen);
    draw_vline_indexed(pixels, stride, width, height, x0, y0, y1, pen);
    draw_vline_indexed(pixels, stride, width, height, x1, y0, y1, pen);
}

/// Rectangle outline shrunk one pixel on every side, the oracle's inset
/// readout-box variant. Degenerate rectangles are not drawn.
pub fn draw_rect_outline_shrunk_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    if x1 - x0 < 2 || y1 - y0 < 2 {
        return;
    }
    draw_rect_outline_indexed(pixels, stride, width, height, x0 + 1, y0 + 1, x1 - 1, y1 - 1, pen);
}

/// Dotted rectangle outline over inclusive edges.
pub fn draw_rect_outline_dotted_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    draw_hline_dotted_indexed(pixels, stride, width, height, x0, x1, y0, pen);
    draw_hline_dotted_indexed(pixels, stride, width, height, x0, x1, y1, pen);
    draw_vline_dotted_indexed(pixels, stride, width, height, x0, y0, y1, pen);
    draw_vline_dotted_indexed(pixels, stride, width, height, x1, y0, y1, pen);
}

/// Eight-segment corner-bracket rectangle, the oracle's `004520ee`
/// primitive. For positive width `W = x1-x0` and height `H = y1-y0` each arm
/// length is `W>>2`/`H>>2` (signed arithmetic shift in the oracle), endpoints
/// inclusive: the top and bottom edges carry only the left/right quarter
/// intervals and the left/right edges only the top/bottom quarter intervals.
pub fn draw_rect_corner_brackets_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    pen: u8,
) {
    let w = x1 - x0;
    let h = y1 - y0;
    let qw = w >> 2;
    let qh = h >> 2;
    // Top and bottom edge arms.
    draw_hline_indexed(pixels, stride, width, height, x0, x0 + qw, y0, pen);
    draw_hline_indexed(pixels, stride, width, height, x1 - qw, x1, y0, pen);
    draw_hline_indexed(pixels, stride, width, height, x0, x0 + qw, y1, pen);
    draw_hline_indexed(pixels, stride, width, height, x1 - qw, x1, y1, pen);
    // Left and right edge arms.
    draw_vline_indexed(pixels, stride, width, height, x0, y0, y0 + qh, pen);
    draw_vline_indexed(pixels, stride, width, height, x0, y1 - qh, y1, pen);
    draw_vline_indexed(pixels, stride, width, height, x1, y0, y0 + qh, pen);
    draw_vline_indexed(pixels, stride, width, height, x1, y1 - qh, y1, pen);
}

/// Midpoint ellipse outline. `rx` and `ry` are radii in pixels.
pub fn draw_ellipse_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    cx: i32,
    cy: i32,
    rx: i32,
    ry: i32,
    pen: u8,
) {
    if rx < 0 || ry < 0 {
        return;
    }
    if rx == 0 || ry == 0 {
        draw_line_indexed(pixels, stride, width, height, cx - rx, cy - ry, cx + rx, cy + ry, pen);
        return;
    }
    let rx2 = rx as i64 * rx as i64;
    let ry2 = ry as i64 * ry as i64;
    let mut x = 0i64;
    let mut y = ry as i64;
    let mut px = 0i64;
    let mut py = 2 * rx2 * y;

    let mut plot4 = |x: i64, y: i64| {
        put_pixel(pixels, stride, width, height, cx + x as i32, cy + y as i32, pen);
        put_pixel(pixels, stride, width, height, cx - x as i32, cy + y as i32, pen);
        put_pixel(pixels, stride, width, height, cx + x as i32, cy - y as i32, pen);
        put_pixel(pixels, stride, width, height, cx - x as i32, cy - y as i32, pen);
    };

    // Region 1.
    let mut d1 = ry2 - rx2 * ry as i64 + rx2 / 4;
    plot4(x, y);
    while px < py {
        x += 1;
        px += 2 * ry2;
        if d1 < 0 {
            d1 += ry2 + px;
        } else {
            y -= 1;
            py -= 2 * rx2;
            d1 += ry2 + px - py;
        }
        plot4(x, y);
    }

    // Region 2.
    let mut d2 = ry2 * (x * x + x) + ry2 / 4 + rx2 * (y - 1) * (y - 1) - rx2 * ry2;
    while y >= 0 {
        plot4(x, y);
        y -= 1;
        py -= 2 * rx2;
        if d2 > 0 {
            d2 += rx2 - py;
        } else {
            x += 1;
            px += 2 * ry2;
            d2 += rx2 - py + px;
        }
    }
}

/// Circle outline in one palette index.
pub fn draw_circle_indexed(
    pixels: &mut [u8],
    stride: usize,
    width: usize,
    height: usize,
    cx: i32,
    cy: i32,
    radius: i32,
    pen: u8,
) {
    draw_ellipse_indexed(pixels, stride, width, height, cx, cy, radius, radius, pen);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf() -> Vec<u8> {
        vec![0u8; 100]
    }

    #[test]
    fn horizontal_run_is_inclusive_and_clipped() {
        let mut p = buf();
        draw_hline_indexed(&mut p, 10, 10, 10, -4, 4, 2, 9);
        for x in 0..=4 {
            assert_eq!(p[20 + x], 9);
        }
        assert_eq!(p[25], 0);
    }

    #[test]
    fn vertical_thickness_matches_oracle_footprints() {
        let mut p = buf();
        draw_vline_thick_indexed(&mut p, 10, 10, 10, 5, 2, 2, 3, 7);
        assert_eq!(p[24], 7);
        assert_eq!(p[25], 7);
        assert_eq!(p[26], 7);
        let mut q = buf();
        draw_vline_thick_indexed(&mut q, 10, 10, 10, 5, 2, 2, 2, 7);
        assert_eq!(q[25], 7);
        assert_eq!(q[26], 7);
        assert_eq!(q[24], 0);
    }

    #[test]
    fn solid_rect_clips_negative_origin() {
        let mut p = buf();
        fill_rect_indexed(&mut p, 10, 10, 10, -2, -1, 4, 3, 8);
        assert_eq!(p[0], 8);
        assert_eq!(p[1], 8);
        assert_eq!(p[10], 8);
        assert_eq!(p[2], 0);
        assert_eq!(p[20], 0);
        assert_eq!(p[30], 0);
    }

    #[test]
    fn clipped_diagonal_reaches_framebuffer_edge() {
        let mut p = buf();
        draw_line_indexed(&mut p, 10, 10, 10, -5, -5, 4, 4, 6);
        assert_eq!(p[0], 6);
        assert_eq!(p[44], 6);
        assert_eq!(clip_line(10, 10, -5, 0, -1, 5), None);
    }

    #[test]
    fn dotted_horizontal_pattern_is_four_on_four_off() {
        let mut p = buf();
        draw_hline_dotted_indexed(&mut p, 10, 10, 10, 0, 9, 0, 5);
        let xs: Vec<usize> = (0..10).filter(|&x| p[x] == 5).collect();
        assert_eq!(xs, vec![0, 1, 2, 3, 8, 9]);
    }

    #[test]
    fn rect_outline_uses_inclusive_edges() {
        let mut p = buf();
        draw_rect_outline_indexed(&mut p, 10, 10, 10, 2, 3, 5, 6, 4);
        assert_eq!(p[32], 4);
        assert_eq!(p[35], 4);
        assert_eq!(p[62], 4);
        assert_eq!(p[65], 4);
        assert_eq!(p[44], 0);
    }

    #[test]
    fn circle_is_symmetric() {
        let mut p = vec![0u8; 21 * 21];
        draw_circle_indexed(&mut p, 21, 21, 21, 10, 10, 4, 3);
        for y in 0..21 {
            for x in 0..21 {
                assert_eq!(p[y * 21 + x], p[y * 21 + (20 - x)], "horizontal symmetry at {x},{y}");
                assert_eq!(p[y * 21 + x], p[(20 - y) * 21 + x], "vertical symmetry at {x},{y}");
            }
        }
        assert_eq!(p[10 * 21 + 14], 3);
        assert_eq!(p[14 * 21 + 10], 3);
    }

    #[test]
    fn oracle_ellipse_uses_square_pixel_presentation_aspect() {
        assert_eq!(oracle_ellipse_aspect_q16(320, 200), 54613);
        assert_eq!(presentation_ellipse_aspect_q16(320, 200), 0x1_0000);
        assert_eq!(presentation_ellipse_aspect_q16(640, 480), 0x1_0000);
        let mut p = vec![0u8; 320 * 200];
        draw_ellipse_oracle_indexed(&mut p, 320, 320, 200, 160, 100, 12, 7);
        assert_eq!(p[100 * 320 + 172], 7, "right horizontal extremum");
        assert_eq!(p[100 * 320 + 148], 7, "left horizontal extremum");
        assert_eq!(p[88 * 320 + 160], 7, "square-pixel top extremum");
        assert_eq!(p[112 * 320 + 160], 7, "square-pixel bottom extremum");
    }
}
