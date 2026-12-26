//! Eurocopter Tiger cockpit profile.
//!
//! Original composition from cockpit reference photography: a wide curved
//! black instrument panel under a continuous glareshield lip, twin dominant
//! MFDs with dense button columns, keypad consoles sweeping down the sides,
//! and a faceted angular windshield frame. Green-on-black avionics accents
//! with yellow edging, typical of the Tiger's NVG-compatible lighting.

use super::canvas::{CockpitTheme, Paint};
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect, PanelExtension};

const TIGER_THEME: CockpitTheme = CockpitTheme {
    black: [4, 5, 6],
    panel_dark: [18, 20, 22],
    panel: [38, 41, 44],
    panel_light: [86, 90, 94],
    edge: [148, 148, 140],
    rubber: [8, 9, 10],
    green: [120, 255, 96],
    green_dim: [26, 130, 44],
    amber: [255, 200, 40],
    red: [228, 52, 36],
    white: [222, 222, 206],
};

pub(crate) const TIGER_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 340,
    left_display: DesignRect::new(150, 302, 160, 108),
    right_display: DesignRect::new(330, 302, 160, 108),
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

fn thick_line(
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    thickness: i32,
    paint: Paint,
) -> CockpitElement {
    CockpitElement::ThickLine {
        x0,
        y0,
        x1,
        y1,
        thickness,
        paint,
    }
}

fn circle(cx: i32, cy: i32, radius: i32, paint: Paint) -> CockpitElement {
    CockpitElement::Circle { cx, cy, radius, paint }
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
    // Faceted angular windshield frames converging toward the brow, with a
    // short center post - geometric like the airframe itself.
    elements.extend([
        thick_line(30, 200, 110, 60, 7, Rubber),
        thick_line(110, 60, 200, 0, 6, Rubber),
        thick_line(610, 200, 530, 60, 7, Rubber),
        thick_line(530, 60, 440, 0, 6, Rubber),
        thick_line(318, 0, 319, 130, 4, Rubber),
        thick_line(180, 130, 460, 130, 4, Rubber),
    ]);
    for (x, y) in [(86, 112), (152, 30), (554, 112), (488, 30), (319, 66)] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Wide curved panel: nearly flat across the center, curling down at
    // the far ends like the real one-piece Tiger panel.
    let contour = [
        (0, 366),
        (30, 360),
        (70, 348),
        (110, 336),
        (140, 326),
        (170, 318),
        (470, 318),
        (500, 326),
        (530, 336),
        (570, 348),
        (610, 360),
        (640, 366),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 10 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let inset: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 15 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: inset.clone(),
        paint: PanelDark,
    });
    for pair in contour[..12].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 30 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel,
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: inset,
            spacing: 9,
            seed: 0x716e_2007,
            dark: Black,
            light: PanelDark,
        },
    ]);
}

fn push_glareshield(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(
            &[
                (110, 302),
                (530, 302),
                (560, 312),
                (570, 326),
                (558, 334),
                (536, 318),
                (520, 312),
                (120, 312),
                (104, 318),
                (82, 334),
                (70, 326),
                (80, 312),
            ],
            Rubber,
        ),
        poly(
            &[(122, 306), (518, 306), (542, 314), (548, 322), (538, 324), (522, 314), (118, 314), (102, 324), (92, 322), (98, 314)],
            PanelDark,
        ),
    ]);
}

fn push_side_avionics(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Left: keypad/control panel block sweeping down; right: system page
    // keys and small gauges, all green-edged like the NVIS lighting.
    elements.extend([
        rect(40, 330, 136, 452, PanelDark),
        outline(40, 330, 136, 452, Edge),
        rect(504, 330, 600, 452, PanelDark),
        outline(504, 330, 600, 452, Edge),
    ]);
    for row in 0..5 {
        for column in 0..4 {
            let x = 50 + column * 23;
            let y = 342 + row * 21;
            elements.extend([
                rect(x, y, x + 16, y + 12, Black),
                outline(x, y, x + 16, y + 12, GreenDim),
            ]);
        }
    }
    for row in 0..3 {
        for column in 0..3 {
            let x = 516 + column * 28;
            let y = 342 + row * 26;
            elements.extend([
                rect(x, y, x + 20, y + 14, Black),
                outline(x, y, x + 20, y + 14, GreenDim),
            ]);
        }
    }
    for index in 0..2 {
        elements.push(gauge(534 + index * 44, 428, 15, 1.2 + index as f32));
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(&[(210, 416), (430, 416), (446, 540), (194, 540)], PanelDark),
        line(210, 416, 194, 520, Edge),
        line(430, 416, 446, 520, Edge),
    ]);
    for row in 0..3 {
        for column in 0..6 {
            let x = 224 + column * 32;
            let y = 424 + row * 16;
            elements.extend([
                rect(x, y, x + 22, y + 10, Black),
                outline(x, y, x + 22, y + 10, if row == 0 { Amber } else { GreenDim }),
            ]);
        }
    }
    // Center stick.
    elements.extend([
        circle(320, 496, 15, Black),
        CockpitElement::Ring {
            cx: 320,
            cy: 496,
            radius: 15,
            paint: Rubber,
        },
        poly(
            &[(314, 484), (326, 484), (330, 510), (336, 540), (304, 540), (310, 510)],
            Rubber,
        ),
    ]);
}

pub(crate) fn tiger_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(192);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_glareshield(&mut elements);
    push_side_avionics(&mut elements);
    push_center_console(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: TIGER_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: TIGER_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: TIGER_THEME,
        elements,
    }
}
