//! Resolution-scaled indexed-color canvas used by procedural cockpit skins.
//!
//! Coordinates entering this canvas are cockpit-design coordinates. The owning
//! cockpit profile defines the design dimensions; the canvas maps those axes
//! independently into the live indexed framebuffer dimensions.

use cg_render::draw2d::{
    draw_ellipse_indexed, draw_hline_indexed, draw_line_indexed, draw_rect_outline_indexed,
    fill_rect_edges_indexed,
};

/// Semantic paint slots and RGB themes are the cg-aircraft content types:
/// the per-aircraft cockpit compositions are authored against them in the
/// content crate, and this renderer consumes the exact same definitions.
pub(crate) use cg_aircraft::cockpit::{CockpitTheme, Paint};

#[derive(Clone, Copy)]
pub(crate) struct Pens {
    pub black: u8,
    pub panel_dark: u8,
    pub panel: u8,
    pub panel_light: u8,
    pub edge: u8,
    pub rubber: u8,
    pub green: u8,
    pub green_dim: u8,
    pub amber: u8,
    pub red: u8,
    pub white: u8,
}

impl Pens {
    /// Resolve theme RGBs into the mission master palette. The theme colors
    /// first pass through the mission palette-adaptation filter - the same
    /// brightness/saturation/color-cast transform the oracle applies to the
    /// retail cockpit artwork palettes before nearest-color negotiation - so
    /// procedural panels pick up the night/desert mission cast exactly like
    /// the byte-decoded PCX panels do.
    pub(crate) fn resolve(
        palette: &[[u8; 3]; 256],
        theme: &CockpitTheme,
        adaptation: (u8, u8, [u8; 3]),
    ) -> Self {
        let (brightness, saturation, rgb) = adaptation;
        let adapt =
            |color: [u8; 3]| cg_render::adapt_color(color, brightness, saturation, rgb);
        let matcher = cg_render::PaletteMatcher::new(palette);
        Pens {
            black: matcher.nearest(adapt(theme.black)),
            panel_dark: matcher.nearest(adapt(theme.panel_dark)),
            panel: matcher.nearest(adapt(theme.panel)),
            panel_light: matcher.nearest(adapt(theme.panel_light)),
            edge: matcher.nearest(adapt(theme.edge)),
            rubber: matcher.nearest(adapt(theme.rubber)),
            green: matcher.nearest(adapt(theme.green)),
            green_dim: matcher.nearest(adapt(theme.green_dim)),
            amber: matcher.nearest(adapt(theme.amber)),
            red: matcher.nearest(adapt(theme.red)),
            white: matcher.nearest(adapt(theme.white)),
        }
    }

    pub(crate) fn get(self, paint: Paint) -> u8 {
        match paint {
            Paint::Black => self.black,
            Paint::PanelDark => self.panel_dark,
            Paint::Panel => self.panel,
            Paint::PanelLight => self.panel_light,
            Paint::Edge => self.edge,
            Paint::Rubber => self.rubber,
            Paint::Green => self.green,
            Paint::GreenDim => self.green_dim,
            Paint::Amber => self.amber,
            Paint::Red => self.red,
            Paint::White => self.white,
        }
    }
}

pub(crate) struct Canvas<'a> {
    pub pixels: &'a mut [u8],
    pub width: usize,
    pub height: usize,
    pub logical_height: usize,
    pub design_width: i32,
    pub design_height: i32,
    /// Horizontal scaling reference. Normally identical to `width`; the
    /// margined seat-shift canvas widens the rows without rescaling the
    /// artwork, so scaling keys off the unmargined width instead.
    pub scale_width: usize,
    /// Device-column offset added to every mapped design x. The margined
    /// canvas anchors design x=0 one margin width inside the wider rows so
    /// artwork drawn past either design edge has somewhere to live.
    pub x_offset: i32,
}

impl Canvas<'_> {
    pub(crate) fn sx(&self, x: i32) -> i32 {
        x * self.scale_width as i32 / self.design_width.max(1) + self.x_offset
    }

    pub(crate) fn sy(&self, y: i32) -> i32 {
        y * self.logical_height as i32 / self.design_height.max(1)
    }

    fn point(&self, point: (i32, i32)) -> (i32, i32) {
        (self.sx(point.0), self.sy(point.1))
    }

    pub(crate) fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, pen: u8) {
        fill_rect_edges_indexed(
            self.pixels,
            self.width,
            self.width,
            self.height,
            self.sx(x0),
            self.sy(y0),
            self.sx(x1),
            self.sy(y1),
            pen,
        );
    }

    pub(crate) fn outline(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, pen: u8) {
        draw_rect_outline_indexed(
            self.pixels,
            self.width,
            self.width,
            self.height,
            self.sx(x0),
            self.sy(y0),
            self.sx(x1),
            self.sy(y1),
            pen,
        );
    }

    pub(crate) fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, pen: u8) {
        draw_line_indexed(
            self.pixels,
            self.width,
            self.width,
            self.height,
            self.sx(x0),
            self.sy(y0),
            self.sx(x1),
            self.sy(y1),
            pen,
        );
    }

    pub(crate) fn fill_poly(&mut self, points: &[(i32, i32)], pen: u8) {
        let mapped: Vec<(i32, i32)> = points.iter().map(|&point| self.point(point)).collect();
        self.fill_poly_device(&mapped, pen);
    }

    fn fill_poly_device(&mut self, points: &[(i32, i32)], pen: u8) {
        if points.len() < 3 || self.width == 0 || self.height == 0 {
            return;
        }
        let min_y = points.iter().map(|point| point.1).min().unwrap().max(0);
        let max_y = points
            .iter()
            .map(|point| point.1)
            .max()
            .unwrap()
            .min(self.height as i32 - 1);
        for y in min_y..=max_y {
            let scan_y = y as f32 + 0.5;
            let mut intersections = Vec::new();
            for index in 0..points.len() {
                let a = points[index];
                let b = points[(index + 1) % points.len()];
                if a.1 == b.1 {
                    continue;
                }
                let (ya, yb) = (a.1 as f32, b.1 as f32);
                if (scan_y >= ya && scan_y < yb) || (scan_y >= yb && scan_y < ya) {
                    let t = (scan_y - ya) / (yb - ya);
                    intersections.push(a.0 as f32 + t * (b.0 - a.0) as f32);
                }
            }
            intersections.sort_by(|a, b| a.total_cmp(b));
            for pair in intersections.chunks_exact(2) {
                let x0 = pair[0].ceil() as i32;
                let x1 = pair[1].floor() as i32;
                draw_hline_indexed(
                    self.pixels,
                    self.width,
                    self.width,
                    self.height,
                    x0,
                    x1,
                    y,
                    pen,
                );
            }
        }
    }

    pub(crate) fn thick_line(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        thickness: i32,
        pen: u8,
    ) {
        let (ax, ay) = self.point((x0, y0));
        let (bx, by) = self.point((x1, y1));
        let dx = (bx - ax) as f32;
        let dy = (by - ay) as f32;
        let length = (dx * dx + dy * dy).sqrt();
        if length < 0.5 {
            self.circle(x0, y0, thickness.max(1), pen);
            return;
        }
        let scaled_thickness = ((thickness * self.scale_width as i32 / self.design_width.max(1)).max(1)) as f32;
        let half = scaled_thickness / 2.0;
        let nx = -dy / length * half;
        let ny = dx / length * half;
        self.fill_poly_device(
            &[
                (ax + nx as i32, ay + ny as i32),
                (bx + nx as i32, by + ny as i32),
                (bx - nx as i32, by - ny as i32),
                (ax - nx as i32, ay - ny as i32),
            ],
            pen,
        );
    }

    pub(crate) fn circle(&mut self, cx: i32, cy: i32, radius: i32, pen: u8) {
        let (cx, cy) = self.point((cx, cy));
        let rx = (radius * self.scale_width as i32 / self.design_width.max(1)).max(1);
        let ry = (radius * self.logical_height as i32 / self.design_height.max(1)).max(1);
        for yy in -ry..=ry {
            let vertical = yy as i64 * yy as i64;
            let span = if ry == 0 || vertical > ry as i64 * ry as i64 {
                0
            } else {
                let fraction = 1.0 - vertical as f32 / (ry as f32 * ry as f32);
                (rx as f32 * fraction.sqrt()) as i32
            };
            draw_hline_indexed(
                self.pixels,
                self.width,
                self.width,
                self.height,
                cx - span,
                cx + span,
                cy + yy,
                pen,
            );
        }
    }

    pub(crate) fn ring(&mut self, cx: i32, cy: i32, radius: i32, pen: u8) {
        draw_ellipse_indexed(
            self.pixels,
            self.width,
            self.width,
            self.height,
            self.sx(cx),
            self.sy(cy),
            (radius * self.scale_width as i32 / self.design_width.max(1)).max(1),
            (radius * self.logical_height as i32 / self.design_height.max(1)).max(1),
            pen,
        );
    }
}
