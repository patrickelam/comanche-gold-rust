//! Declarative vector-plan renderer for procedural forward cockpits.
//!
//! A cockpit profile owns one coordinate-space layout plus a vector plan. The
//! layout is the contract consumed by mission rendering: it fixes the world
//! aperture and the two live MFD slots. The plan is only decoration. This
//! separation keeps live-display placement deterministic while allowing each
//! aircraft cockpit to be iterated as independent vector art.

use crate::cockpit_canvas::{Canvas, CockpitTheme, Paint, Pens};
use crate::{hud, mfd};
use cg_asset::FntFont;
use cg_render::text::{draw_text_indexed, measure_text};

/// Rectangle in a cockpit profile's design coordinate space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DesignRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl DesignRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
}

/// How generated panel art fills the extra forward-panel rows used by the
/// oracle pitch-slide compositor.
// Transparent is part of the extension contract for future profiles even
// though the first Apache profile repeats its bottom row.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanelExtension {
    /// Leave rows below the visible logical frame transparent/black.
    Transparent,
    /// Repeat the final visible row. This is useful while a profile's visible
    /// reference layout is authored only through the bottom screen edge.
    RepeatBottomRow,
}

/// Resolution-independent cockpit layout contract. Coordinates are design
/// units, not pixels. `left_display` and `right_display` are the single source
/// of truth for both transparent artwork holes and live MFD rendering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CockpitLayout {
    pub design_width: i32,
    pub design_height: i32,
    /// Bottom of the outside-world aperture in design units.
    pub world_bottom: i32,
    pub left_display: DesignRect,
    pub right_display: DesignRect,
    /// Rotor spin-up art normally uses the retail page's fixed internal
    /// viewport. Large square custom displays look better when that page is
    /// allowed to use the full supplied rectangle.
    pub rotor_instrument_fill_height: bool,
    /// The artwork carries transparent openings below `world_bottom` (chin
    /// or foot windows), so the world render aperture must extend to the
    /// frame bottom. The voxel fan is linear in scanline quantum and
    /// zero-anchored at the unextended aperture center, so the continuation
    /// rows are geometrically exact as long as the camera horizon stays
    /// anchored to the unextended center.
    pub extend_aperture_to_frame_bottom: bool,
    pub panel_extension: PanelExtension,
}

/// Procedural vector primitive. The variants are deliberately semantic and
/// reusable rather than aircraft-specific; aircraft modules assemble these
/// primitives into a cockpit composition.
#[derive(Clone, Debug)]
pub(crate) enum CockpitElement {
    FillPolygon {
        points: Vec<(i32, i32)>,
        paint: Paint,
    },
    Rect {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: Paint,
    },
    RectOutline {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: Paint,
    },
    Line {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: Paint,
    },
    ThickLine {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        thickness: i32,
        paint: Paint,
    },
    Circle {
        cx: i32,
        cy: i32,
        radius: i32,
        paint: Paint,
    },
    Ring {
        cx: i32,
        cy: i32,
        radius: i32,
        paint: Paint,
    },
    RivetLine {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        count: i32,
        paint: Paint,
    },
    HazardStripes {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    },
    SurfaceNoise {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        spacing: i32,
        seed: u32,
        dark: Paint,
        light: Paint,
    },
    SurfaceNoiseInPolygon {
        points: Vec<(i32, i32)>,
        spacing: i32,
        seed: u32,
        dark: Paint,
        light: Paint,
    },
    Gauge {
        cx: i32,
        cy: i32,
        radius: i32,
        needle_angle: f32,
    },
    AttitudeGauge {
        cx: i32,
        cy: i32,
    },
    /// Heavy multi-function-display surround. The rectangle is the live
    /// transparent display opening, not the outer bezel extent.
    DisplayBezel {
        display: DesignRect,
    },
    /// Punch a transparent opening through everything painted so far by
    /// filling the polygon with the transparent zero key. Ordering matters:
    /// later elements paint back over the opening, so window frames and
    /// bezels must follow the erase. Used for chin/foot windows that open
    /// the lower panel corners to the outside world.
    ErasePolygon {
        points: Vec<(i32, i32)>,
    },
    /// Static text baked into the panel skin. Dynamic cockpit data belongs in
    /// the runtime instrument/MFD passes, not in this generated artwork.
    StaticText {
        center_x: i32,
        y: i32,
        text: &'static str,
        paint: Paint,
    },
}

/// Decorative vector plan for one cockpit profile. Layout is intentionally
/// not stored here so artwork cannot accidentally define a second, divergent
/// set of display holes.
#[derive(Clone, Debug)]
pub(crate) struct CockpitPlan {
    pub theme: CockpitTheme,
    pub elements: Vec<CockpitElement>,
}

pub(crate) fn scale_design_length(value: i32, output: i32, reference: i32) -> i32 {
    ((value * output + reference - 1) / reference.max(1)).max(1)
}

/// Scale a layout rectangle with floor origins and ceiled positive extents.
/// The same function is used for generated transparency holes and live MFD
/// output, so the two cannot drift apart at non-reference resolutions.
pub(crate) fn scale_design_rect(
    layout: &CockpitLayout,
    rect: DesignRect,
    width: i32,
    height: i32,
) -> mfd::Rect {
    mfd::Rect {
        x: rect.x * width / layout.design_width.max(1),
        y: rect.y * height / layout.design_height.max(1),
        w: scale_design_length(rect.w, width, layout.design_width),
        h: scale_design_length(rect.h, height, layout.design_height),
    }
}

fn rivets(canvas: &mut Canvas<'_>, x0: i32, y0: i32, x1: i32, y1: i32, count: i32, pen: u8) {
    for step in 1..count.max(1) {
        let x = x0 + (x1 - x0) * step / count;
        let y = y0 + (y1 - y0) * step / count;
        canvas.circle(x, y, 2, pen);
    }
}

fn striped_rect(canvas: &mut Canvas<'_>, x0: i32, y0: i32, x1: i32, y1: i32, pens: Pens) {
    canvas.rect(x0, y0, x1, y1, pens.amber);
    for stripe in 0..((x1 - x0 + y1 - y0) / 8 + 2) {
        let x = x0 + stripe * 8;
        canvas.line(x, y1, x + (y1 - y0), y0, pens.black);
        canvas.line(x + 2, y1, x + (y1 - y0) + 2, y0, pens.black);
    }
    canvas.outline(x0, y0, x1, y1, pens.edge);
}

fn surface_noise(
    canvas: &mut Canvas<'_>,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    spacing: i32,
    seed: u32,
    dark: u8,
    light: u8,
) {
    let spacing = spacing.max(3);
    for cell_y in (y0 / spacing)..=(y1 / spacing) {
        for cell_x in (x0 / spacing)..=(x1 / spacing) {
            let mut hash = (cell_x as u32).wrapping_mul(0x9e37_79b9)
                ^ (cell_y as u32).wrapping_mul(0x85eb_ca6b)
                ^ seed;
            hash ^= hash >> 16;
            hash = hash.wrapping_mul(0x7feb_352d);
            hash ^= hash >> 15;
            let x = cell_x * spacing + (hash % spacing as u32) as i32;
            let y = cell_y * spacing + ((hash >> 8) % spacing as u32) as i32;
            if x < x0 || x > x1 || y < y0 || y > y1 {
                continue;
            }
            let px = canvas.sx(x);
            let py = canvas.sy(y);
            if px < 0 || py < 0 || px >= canvas.width as i32 || py >= canvas.height as i32 {
                continue;
            }
            let pen = if hash & 0x20_00 != 0 { light } else { dark };
            canvas.pixels[py as usize * canvas.width + px as usize] = pen;
        }
    }
}

fn point_in_polygon(points: &[(i32, i32)], x: i32, y: i32) -> bool {
    let mut inside = false;
    let mut previous = points.len().saturating_sub(1);
    for current in 0..points.len() {
        let (xi, yi) = points[current];
        let (xj, yj) = points[previous];
        if (yi > y) != (yj > y) {
            let intersect_x = xj as f32
                + (xi - xj) as f32 * (y - yj) as f32 / (yi - yj) as f32;
            if (x as f32) < intersect_x {
                inside = !inside;
            }
        }
        previous = current;
    }
    inside
}

fn surface_noise_in_polygon(
    canvas: &mut Canvas<'_>,
    points: &[(i32, i32)],
    spacing: i32,
    seed: u32,
    dark: u8,
    light: u8,
) {
    if points.len() < 3 {
        return;
    }
    let spacing = spacing.max(3);
    let min_x = points.iter().map(|point| point.0).min().unwrap();
    let max_x = points.iter().map(|point| point.0).max().unwrap();
    let min_y = points.iter().map(|point| point.1).min().unwrap();
    let max_y = points.iter().map(|point| point.1).max().unwrap();
    for cell_y in (min_y / spacing)..=(max_y / spacing) {
        for cell_x in (min_x / spacing)..=(max_x / spacing) {
            let mut hash = (cell_x as u32).wrapping_mul(0x9e37_79b9)
                ^ (cell_y as u32).wrapping_mul(0x85eb_ca6b)
                ^ seed;
            hash ^= hash >> 16;
            hash = hash.wrapping_mul(0x7feb_352d);
            hash ^= hash >> 15;
            let x = cell_x * spacing + (hash % spacing as u32) as i32;
            let y = cell_y * spacing + ((hash >> 8) % spacing as u32) as i32;
            if !point_in_polygon(points, x, y) {
                continue;
            }
            let px = canvas.sx(x);
            let py = canvas.sy(y);
            let radius = ((hash >> 19) & 1) as i32;
            let pen = if hash & 0x20_00 != 0 { light } else { dark };
            for yy in -radius..=radius {
                for xx in -radius..=radius {
                    let x = px + xx;
                    let y = py + yy;
                    if x >= 0 && y >= 0 && x < canvas.width as i32 && y < canvas.height as i32 {
                        canvas.pixels[y as usize * canvas.width + x as usize] = pen;
                    }
                }
            }
        }
    }
}

fn gauge(canvas: &mut Canvas<'_>, cx: i32, cy: i32, radius: i32, needle_angle: f32, pens: Pens) {
    canvas.circle(cx, cy, radius, pens.black);
    canvas.ring(cx, cy, radius, pens.edge);
    canvas.ring(cx, cy, radius - 2, pens.panel_light);
    for tick in 0..12 {
        let angle = tick as f32 * std::f32::consts::TAU / 12.0;
        let inner = radius - if tick % 3 == 0 { 8 } else { 5 };
        let x0 = cx + (inner as f32 * angle.cos()) as i32;
        let y0 = cy + (inner as f32 * angle.sin()) as i32;
        let x1 = cx + ((radius - 2) as f32 * angle.cos()) as i32;
        let y1 = cy + ((radius - 2) as f32 * angle.sin()) as i32;
        canvas.line(x0, y0, x1, y1, pens.white);
    }
    let x1 = cx + ((radius - 7) as f32 * needle_angle.cos()) as i32;
    let y1 = cy + ((radius - 7) as f32 * needle_angle.sin()) as i32;
    canvas.line(cx, cy, x1, y1, pens.red);
    canvas.circle(cx, cy, 3, pens.edge);
}

fn display_bezel(canvas: &mut Canvas<'_>, display: DesignRect, pens: Pens) {
    let DesignRect { x, y, w, h } = display;
    canvas.rect(x - 17, y - 14, x + w + 17, y + h + 22, pens.rubber);
    canvas.outline(x - 17, y - 14, x + w + 17, y + h + 22, pens.edge);
    canvas.rect(x - 8, y - 7, x + w + 8, y + h + 8, pens.black);
    canvas.outline(x - 8, y - 7, x + w + 8, y + h + 8, pens.panel_light);

    for index in 0..6 {
        let bx = x + 12 + index * (w - 24) / 5;
        canvas.rect(bx - 4, y - 12, bx + 4, y - 5, pens.panel_light);
        canvas.rect(bx - 3, y - 11, bx + 3, y - 7, pens.panel_dark);
        canvas.rect(bx - 4, y + h + 10, bx + 4, y + h + 17, pens.panel_light);
        canvas.rect(bx - 3, y + h + 11, bx + 3, y + h + 15, pens.panel_dark);
    }
    for index in 0..5 {
        let by = y + 15 + index * (h - 30) / 4;
        canvas.rect(x - 14, by - 4, x - 7, by + 4, pens.panel_light);
        canvas.rect(x - 13, by - 3, x - 9, by + 3, pens.panel_dark);
        canvas.rect(x + w + 7, by - 4, x + w + 14, by + 4, pens.panel_light);
        canvas.rect(x + w + 9, by - 3, x + w + 13, by + 3, pens.panel_dark);
    }
    for (sx, sy) in [
        (x - 12, y - 9),
        (x + w + 12, y - 9),
        (x - 12, y + h + 15),
        (x + w + 12, y + h + 15),
    ] {
        canvas.circle(sx, sy, 3, pens.edge);
    }
}

fn attitude_gauge(canvas: &mut Canvas<'_>, cx: i32, cy: i32, pens: Pens) {
    canvas.circle(cx, cy, 34, pens.black);
    canvas.fill_poly(
        &[(cx - 29, cy), (cx + 29, cy), (cx + 24, cy + 22), (cx - 24, cy + 22)],
        pens.panel_dark,
    );
    canvas.fill_poly(
        &[(cx - 29, cy), (cx + 29, cy), (cx + 24, cy - 22), (cx - 24, cy - 22)],
        pens.white,
    );
    canvas.ring(cx, cy, 34, pens.edge);
    canvas.line(cx - 30, cy, cx + 30, cy, pens.black);
    canvas.line(cx - 13, cy, cx - 4, cy, pens.black);
    canvas.line(cx + 4, cy, cx + 13, cy, pens.black);
    canvas.line(cx, cy - 5, cx, cy + 2, pens.black);
    canvas.circle(cx, cy, 3, pens.amber);
}

fn panel_font<'a>(width: usize, fonts: &'a hud::HudFonts) -> Option<&'a FntFont> {
    if width >= 1600 {
        fonts.hud16.as_ref().or(fonts.hud12.as_ref()).or(fonts.hud8.as_ref())
    } else if width >= 800 {
        fonts.hud12.as_ref().or(fonts.hud8.as_ref()).or(fonts.hud16.as_ref())
    } else {
        fonts.hud8.as_ref().or(fonts.hud12.as_ref()).or(fonts.hud16.as_ref())
    }
}

fn draw_centered_text(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    logical_height: usize,
    layout: &CockpitLayout,
    center_x: i32,
    design_y: i32,
    text: &str,
    pen: u8,
    font: &FntFont,
) {
    let measured = measure_text(font, 0, 0, text);
    let x = center_x * width as i32 / layout.design_width.max(1) - measured.max_x / 2;
    let y = design_y * logical_height as i32 / layout.design_height.max(1);
    let _ = draw_text_indexed(pixels, width, width, height, font, x, y, text, pen);
}

fn erase_display_holes(
    normal: &mut [u8],
    zones: &mut [u8],
    width: usize,
    height: usize,
    logical_height: usize,
    layout: &CockpitLayout,
) {
    for display in [layout.left_display, layout.right_display] {
        let rect = scale_design_rect(layout, display, width as i32, logical_height as i32);
        for y in rect.y..rect.y + rect.h {
            if y < 0 || y as usize >= height {
                continue;
            }
            for x in rect.x..rect.x + rect.w {
                if x < 0 || x as usize >= width {
                    continue;
                }
                let index = y as usize * width + x as usize;
                normal[index] = 0;
                zones[index] = 0;
            }
        }
    }
}

fn assign_zones(
    normal: &[u8],
    zones: &mut [u8],
    width: usize,
    logical_height: usize,
    layout: &CockpitLayout,
) {
    let windscreen_bottom = scale_design_length(
        layout.world_bottom,
        logical_height as i32,
        layout.design_height,
    );
    for (index, zone) in zones.iter_mut().enumerate() {
        if normal[index] == 0 {
            continue;
        }
        let x = (index % width) as i32;
        let y = (index / width) as i32;
        *zone = if y < windscreen_bottom {
            if x < width as i32 / 3 {
                2
            } else if x > width as i32 * 2 / 3 {
                3
            } else {
                1
            }
        } else if x < width as i32 / 3 {
            6
        } else if x > width as i32 * 2 / 3 {
            7
        } else {
            5
        };
    }
}

/// Horizontal cockpit-art displacement in screen pixels for a seat lateral
/// offset in model-attachment units. Positive lateral - the right seat -
/// moves the panel artwork left: the pilot eye sits right of the airframe
/// centerline while the panel stays fixed to the airframe, so the panel
/// appears shifted opposite the seat. The 2500-units-per-design-pixel ratio
/// is a presentation tunable, not a geometric derivation - a physically exact
/// angular shift would push half the panel off screen.
pub(crate) fn seat_art_shift_px(lateral: i32, width: usize) -> i32 {
    -((lateral as i64 * width as i64) / (2500 * 640)) as i32
}

/// Shift indexed pixel rows horizontally by `shift` pixels (positive moves
/// content right). Vacated columns fall back to the transparent zero key so
/// the pilot-side screen edge opens additional outside visibility instead of
/// smearing panel edge pixels.
pub(crate) fn shift_rows_horizontal(pixels: &mut [u8], width: usize, shift: i32) {
    if width == 0 || shift == 0 {
        return;
    }
    let magnitude = (shift.unsigned_abs() as usize).min(width);
    for row in pixels.chunks_exact_mut(width) {
        if shift > 0 {
            row.copy_within(0..width - magnitude, magnitude);
            row[..magnitude].fill(0);
        } else {
            row.copy_within(magnitude..width, 0);
            row[width - magnitude..].fill(0);
        }
    }
}

/// Render one cockpit vector plan into the same normal/zone pixel channels
/// consumed by the oracle cockpit compositor. Index zero remains transparent.
pub(crate) fn render_plan(
    layout: &CockpitLayout,
    plan: &CockpitPlan,
    width: usize,
    height: usize,
    palette: &[[u8; 3]; 256],
    fonts: &hud::HudFonts,
    adaptation: (u8, u8, [u8; 3]),
) -> (Vec<u8>, Vec<u8>) {
    let forward_extra_rows = (height + 16) >> 5;
    let packed_height = height + forward_extra_rows;
    let mut normal = vec![0u8; width * packed_height];
    let mut zones = vec![0u8; width * packed_height];
    let pens = Pens::resolve(palette, &plan.theme, adaptation);
    {
        let mut canvas = Canvas {
            pixels: &mut normal,
            width,
            height: packed_height,
            logical_height: height,
            design_width: layout.design_width,
            design_height: layout.design_height,
        };
        for element in &plan.elements {
            match *element {
                CockpitElement::FillPolygon { ref points, paint } => {
                    canvas.fill_poly(points, pens.get(paint));
                }
                CockpitElement::Rect { x0, y0, x1, y1, paint } => {
                    canvas.rect(x0, y0, x1, y1, pens.get(paint));
                }
                CockpitElement::RectOutline { x0, y0, x1, y1, paint } => {
                    canvas.outline(x0, y0, x1, y1, pens.get(paint));
                }
                CockpitElement::Line { x0, y0, x1, y1, paint } => {
                    canvas.line(x0, y0, x1, y1, pens.get(paint));
                }
                CockpitElement::ThickLine { x0, y0, x1, y1, thickness, paint } => {
                    canvas.thick_line(x0, y0, x1, y1, thickness, pens.get(paint));
                }
                CockpitElement::Circle { cx, cy, radius, paint } => {
                    canvas.circle(cx, cy, radius, pens.get(paint));
                }
                CockpitElement::Ring { cx, cy, radius, paint } => {
                    canvas.ring(cx, cy, radius, pens.get(paint));
                }
                CockpitElement::RivetLine { x0, y0, x1, y1, count, paint } => {
                    rivets(&mut canvas, x0, y0, x1, y1, count, pens.get(paint));
                }
                CockpitElement::HazardStripes { x0, y0, x1, y1 } => {
                    striped_rect(&mut canvas, x0, y0, x1, y1, pens);
                }
                CockpitElement::SurfaceNoise {
                    x0,
                    y0,
                    x1,
                    y1,
                    spacing,
                    seed,
                    dark,
                    light,
                } => {
                    surface_noise(
                        &mut canvas,
                        x0,
                        y0,
                        x1,
                        y1,
                        spacing,
                        seed,
                        pens.get(dark),
                        pens.get(light),
                    );
                }
                CockpitElement::SurfaceNoiseInPolygon {
                    ref points,
                    spacing,
                    seed,
                    dark,
                    light,
                } => {
                    surface_noise_in_polygon(
                        &mut canvas,
                        points,
                        spacing,
                        seed,
                        pens.get(dark),
                        pens.get(light),
                    );
                }
                CockpitElement::Gauge { cx, cy, radius, needle_angle } => {
                    gauge(&mut canvas, cx, cy, radius, needle_angle, pens);
                }
                CockpitElement::AttitudeGauge { cx, cy } => {
                    attitude_gauge(&mut canvas, cx, cy, pens);
                }
                CockpitElement::DisplayBezel { display } => {
                    display_bezel(&mut canvas, display, pens);
                }
                CockpitElement::ErasePolygon { ref points } => {
                    canvas.fill_poly(points, 0);
                }
                CockpitElement::StaticText { .. } => {}
            }
        }
    }
    if let Some(font) = panel_font(width, fonts) {
        for element in &plan.elements {
            if let CockpitElement::StaticText {
                center_x,
                y,
                text,
                paint,
            } = *element
            {
                draw_centered_text(
                    &mut normal,
                    width,
                    packed_height,
                    height,
                    layout,
                    center_x,
                    y,
                    text,
                    pens.get(paint),
                    font,
                );
            }
        }
    }
    erase_display_holes(&mut normal, &mut zones, width, packed_height, height, layout);
    assign_zones(&normal, &mut zones, width, height, layout);
    if layout.panel_extension == PanelExtension::RepeatBottomRow && packed_height > height && height > 0 {
        for y in height..packed_height {
            let source = (height - 1) * width;
            let destination = y * width;
            normal.copy_within(source..source + width, destination);
            zones.copy_within(source..source + width, destination);
        }
    }
    (normal, zones)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> CockpitLayout {
        CockpitLayout {
            design_width: 640,
            design_height: 480,
            world_bottom: 240,
            left_display: DesignRect::new(100, 300, 150, 120),
            right_display: DesignRect::new(390, 300, 150, 120),
            rotor_instrument_fill_height: true,
            extend_aperture_to_frame_bottom: false,
            panel_extension: PanelExtension::RepeatBottomRow,
        }
    }

    #[test]
    fn scaled_display_rectangles_preserve_reference_coordinates() {
        let scaled = scale_design_rect(&layout(), layout().left_display, 640, 480);
        assert_eq!(scaled, mfd::Rect { x: 100, y: 300, w: 150, h: 120 });
    }

    #[test]
    fn scaled_display_rectangles_scale_to_high_resolution() {
        let scaled = scale_design_rect(&layout(), layout().left_display, 1900, 1200);
        assert_eq!(scaled.x, 296);
        assert_eq!(scaled.y, 750);
        assert_eq!(scaled.w, 446);
        assert_eq!(scaled.h, 300);
    }

    #[test]
    fn scaled_display_rectangles_never_collapse() {
        let scaled = scale_design_rect(&layout(), layout().left_display, 320, 200);
        assert!(scaled.w > 0 && scaled.h > 0);
    }
}
