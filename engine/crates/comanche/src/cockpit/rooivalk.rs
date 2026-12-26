//! Denel Rooivalk cockpit profile.
//!
//! Original composition from cockpit reference photography: a wide continuous
//! glareshield hood spanning the panel, two dominant landscape MFDs with
//! dense bezel buttons, a striped warning/caution annunciator block on the
//! left, a row of small analog standby gauges below the displays, and a
//! clock plus backlit keypad on the right. The windscreen is a wide curved
//! single-piece canopy with slim side pillars.

use super::canvas::{CockpitTheme, Paint};
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect, PanelExtension};

const ROOIVALK_THEME: CockpitTheme = CockpitTheme {
    black: [5, 6, 8],
    panel_dark: [24, 27, 31],
    panel: [48, 52, 58],
    panel_light: [96, 100, 106],
    edge: [150, 152, 150],
    rubber: [10, 11, 13],
    green: [86, 255, 96],
    green_dim: [20, 128, 44],
    amber: [255, 192, 40],
    red: [226, 52, 36],
    white: [224, 224, 210],
};

pub(crate) const ROOIVALK_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 360,
    left_display: DesignRect::new(185, 300, 124, 100),
    right_display: DesignRect::new(331, 300, 124, 100),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn poly(points: &[(i32, i32)], paint: Paint) -> CockpitElement {
    CockpitElement::FillPolygon {
        points: points.to_vec(),
        paint,
    }
}

fn rect(x0: i32, y0: i32, x1: i32, y1: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Rect { x0, y0, x1, y1, paint }
}

fn outline(x0: i32, y0: i32, x1: i32, y1: i32, paint: Paint) -> CockpitElement {
    CockpitElement::RectOutline { x0, y0, x1, y1, paint }
}

fn line(x0: i32, y0: i32, x1: i32, y1: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Line { x0, y0, x1, y1, paint }
}

fn circle(cx: i32, cy: i32, radius: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Circle { cx, cy, radius, paint }
}

fn ring(cx: i32, cy: i32, radius: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Ring { cx, cy, radius, paint }
}

fn gauge(cx: i32, cy: i32, radius: i32, needle_angle: f32) -> CockpitElement {
    CockpitElement::Gauge {
        cx,
        cy,
        radius,
        needle_angle,
    }
}

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(
            &[
                (46, 0),
                (84, 0),
                (104, 62),
                (128, 128),
                (156, 196),
                (188, 258),
                (206, 300),
                (180, 300),
                (160, 252),
                (132, 190),
                (106, 124),
                (84, 60),
                (66, 0),
            ],
            PanelDark,
        ),
        poly(
            &[
                (594, 0),
                (556, 0),
                (536, 62),
                (512, 128),
                (484, 196),
                (452, 258),
                (434, 300),
                (460, 300),
                (480, 252),
                (508, 190),
                (534, 124),
                (556, 60),
                (574, 0),
            ],
            PanelDark,
        ),
    ]);
    for (x, y) in [
        (72, 30),
        (92, 80),
        (112, 132),
        (136, 186),
        (162, 240),
        (568, 30),
        (548, 80),
        (528, 132),
        (504, 186),
        (478, 240),
    ] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 352),
        (20, 350),
        (45, 342),
        (75, 330),
        (110, 315),
        (140, 305),
        (170, 298),
        (470, 298),
        (500, 305),
        (530, 315),
        (565, 330),
        (595, 342),
        (620, 350),
        (640, 352),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 12 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let inset: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 17 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: inset.clone(),
        paint: PanelDark,
    });
    for pair in contour[..14].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 36 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel,
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: inset,
            spacing: 9,
            seed: 0x6001_a11c,
            dark: PanelDark,
            light: Panel,
        },
    ]);
}

fn push_glareshield(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(
            &[
                (118, 282),
                (522, 282),
                (556, 292),
                (574, 306),
                (566, 318),
                (540, 306),
                (516, 298),
                (124, 298),
                (100, 306),
                (74, 318),
                (66, 306),
                (84, 292),
            ],
            Rubber,
        ),
        poly(
            &[
                (128, 286),
                (512, 286),
                (540, 294),
                (552, 304),
                (542, 308),
                (518, 298),
                (122, 298),
                (98, 308),
                (88, 304),
                (100, 294),
            ],
            PanelDark,
        ),
    ]);
    for x in (150..=490).step_by(34) {
        elements.push(circle(x, 291, 1, Edge));
    }
}

fn push_warning_panel(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(96, 306, 172, 372, PanelDark),
        outline(96, 306, 172, 372, Edge),
        CockpitElement::HazardStripes {
            x0: 102,
            y0: 312,
            x1: 166,
            y1: 330,
        },
    ]);
    for row in 0..3 {
        for column in 0..4 {
            let x = 104 + column * 16;
            let y = 338 + row * 11;
            elements.push(rect(x, y, x + 11, y + 7, if row == 0 { Amber } else { Black }));
        }
    }
}

fn push_right_equipment(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        circle(575, 322, 15, Black),
        ring(575, 322, 15, Edge),
        ring(575, 322, 11, PanelLight),
        line(575, 322, 575, 312, White),
        line(575, 322, 582, 324, White),
        rect(552, 344, 600, 402, PanelDark),
        outline(552, 344, 600, 402, Edge),
    ]);
    for row in 0..4 {
        for column in 0..3 {
            let x = 558 + column * 14;
            let y = 350 + row * 13;
            elements.extend([
                rect(x, y, x + 10, y + 9, Black),
                outline(x, y, x + 10, y + 9, GreenDim),
            ]);
        }
    }
}

fn push_gauge_row(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(200, 408, 470, 442, PanelDark),
        outline(200, 408, 470, 442, Edge),
    ]);
    for index in 0..6 {
        let x = 224 + index * 44;
        elements.push(gauge(x, 425, 13, 0.6 + index as f32 * 0.9));
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(&[(262, 444), (378, 444), (392, 540), (248, 540)], PanelDark),
        line(262, 444, 248, 520, Edge),
        line(378, 444, 392, 520, Edge),
        circle(320, 484, 16, Black),
        ring(320, 484, 16, Rubber),
        poly(
            &[(314, 470), (326, 470), (330, 500), (336, 540), (304, 540), (310, 500)],
            Rubber,
        ),
    ]);
    for row in 0..2 {
        for column in 0..5 {
            let x = 282 + column * 16;
            let y = 452 + row * 10;
            elements.extend([
                rect(x, y, x + 11, y + 6, Black),
                outline(x, y, x + 11, y + 6, PanelLight),
            ]);
        }
    }
}

fn push_side_consoles(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(&[(0, 390), (54, 362), (96, 540), (0, 540)], PanelDark),
        poly(&[(640, 390), (586, 362), (544, 540), (640, 540)], PanelDark),
        rect(18, 404, 78, 448, PanelDark),
        outline(18, 404, 78, 448, Edge),
        rect(26, 410, 70, 428, Black),
        outline(26, 410, 70, 428, GreenDim),
    ]);
    for row in 0..2 {
        for column in 0..4 {
            let x = 26 + column * 12;
            let y = 434 + row * 8;
            elements.push(rect(x, y, x + 8, y + 5, if row == 0 { PanelLight } else { Black }));
        }
    }
    for row in 0..4 {
        for column in 0..2 {
            let x = 566 + column * 25;
            let y = 414 + row * 12;
            elements.extend([
                rect(x, y, x + 18, y + 7, Black),
                outline(x, y, x + 18, y + 7, PanelLight),
            ]);
        }
    }
}

pub(crate) fn rooivalk_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(160);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_glareshield(&mut elements);
    push_warning_panel(&mut elements);
    push_right_equipment(&mut elements);
    push_gauge_row(&mut elements);
    push_center_console(&mut elements);
    push_side_consoles(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: ROOIVALK_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: ROOIVALK_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: ROOIVALK_THEME,
        elements,
    }
}
