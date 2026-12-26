//! SA-342 Gazelle cockpit profile.
//!
//! Original composition from cockpit reference photography. The Gazelle is a
//! small bubble-canopy helicopter: nearly uninterrupted curved glass all
//! around, thin arcing canopy frames, and a narrow central instrument
//! pedestal shared between the two front seats. The pilot flies from the
//! RIGHT seat, so the composition is biased: the pedestal sits left of screen
//! center and the right-forward quarter stays open glass.

use super::canvas::{CockpitTheme, Paint};
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect, PanelExtension};

const GAZELLE_THEME: CockpitTheme = CockpitTheme {
    black: [6, 7, 8],
    panel_dark: [22, 25, 28],
    panel: [44, 48, 52],
    panel_light: [92, 96, 100],
    edge: [148, 150, 146],
    rubber: [9, 10, 12],
    green: [80, 255, 90],
    green_dim: [18, 124, 42],
    amber: [255, 190, 38],
    red: [224, 50, 34],
    white: [222, 220, 204],
};

pub(crate) const GAZELLE_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 400,
    left_display: DesignRect::new(196, 308, 116, 88),
    right_display: DesignRect::new(322, 308, 116, 88),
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
    // Thin arcing bubble-canopy frames. The right frame sits closer and
    // wider because the pilot flies from the right seat.
    elements.extend([
        thick_line(4, 118, 60, 20, 5, Rubber),
        thick_line(60, 20, 152, 0, 5, Rubber),
        thick_line(636, 96, 574, 16, 6, Rubber),
        thick_line(574, 16, 470, 0, 6, Rubber),
        thick_line(8, 400, 30, 210, 4, Rubber),
        thick_line(30, 210, 4, 118, 4, Rubber),
        thick_line(632, 400, 614, 200, 5, Rubber),
        thick_line(614, 200, 636, 96, 5, Rubber),
    ]);
    for (x, y) in [(58, 24), (18, 190), (577, 20), (620, 180)] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Low narrow shelf biased left of center: the shared center pedestal is
    // to the pilot's left in the right seat.
    let contour = [
        (0, 420),
        (40, 414),
        (90, 404),
        (140, 392),
        (180, 382),
        (220, 376),
        (420, 376),
        (470, 382),
        (520, 394),
        (570, 408),
        (610, 416),
        (640, 420),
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
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 26 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: main_panel.clone(),
        paint: Panel,
    });
    elements.push(CockpitElement::SurfaceNoiseInPolygon {
        points: main_panel,
        spacing: 10,
        seed: 0x6a2e_11e5,
        dark: PanelDark,
        light: Panel,
    });
    for pair in contour[..12].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
}

fn push_pedestal(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Center pedestal glareshield hood over the twin display openings.
    elements.extend([
        poly(
            &[
                (176, 288),
                (458, 288),
                (478, 300),
                (470, 312),
                (448, 302),
                (186, 302),
                (164, 312),
                (156, 300),
            ],
            Rubber,
        ),
        poly(
            &[(186, 293), (448, 293), (462, 301), (454, 305), (442, 300), (198, 300), (186, 305), (178, 301)],
            PanelDark,
        ),
        // Pedestal body below the displays: analog gauges and radio stack.
        poly(&[(200, 402), (434, 402), (448, 540), (186, 540)], PanelDark),
        line(200, 402, 186, 520, Edge),
        line(434, 402, 448, 520, Edge),
    ]);
    for index in 0..4 {
        elements.push(gauge(228 + index * 60, 428, 15, 0.8 + index as f32 * 1.1));
    }
    for row in 0..3 {
        for column in 0..4 {
            let x = 232 + column * 42;
            let y = 456 + row * 13;
            elements.extend([
                rect(x, y, x + 30, y + 9, Black),
                outline(x, y, x + 30, y + 9, PanelLight),
            ]);
        }
    }
    // Small moving-map box on top of the pedestal, left of the displays.
    elements.extend([
        rect(150, 296, 190, 356, PanelDark),
        outline(150, 296, 190, 356, Edge),
        rect(155, 302, 185, 336, Black),
        outline(155, 302, 185, 336, GreenDim),
    ]);
}

fn push_side_details(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Left door-side console strip; the right side stays sparse and low so
    // the pilot's forward-right quarter keeps the bubble-canopy openness.
    elements.extend([
        poly(&[(0, 430), (60, 414), (110, 540), (0, 540)], PanelDark),
        rect(16, 440, 76, 500, PanelDark),
        outline(16, 440, 76, 500, Edge),
    ]);
    for row in 0..4 {
        for column in 0..2 {
            let x = 24 + column * 26;
            let y = 448 + row * 13;
            elements.extend([
                rect(x, y, x + 18, y + 8, Black),
                outline(x, y, x + 18, y + 8, PanelLight),
            ]);
        }
    }
    // Cyclic stick in front of the right-seat pilot.
    elements.extend([
        circle(470, 500, 15, Black),
        CockpitElement::Ring {
            cx: 470,
            cy: 500,
            radius: 15,
            paint: Rubber,
        },
        poly(
            &[(464, 486), (476, 486), (480, 514), (486, 540), (454, 540), (460, 514)],
            Rubber,
        ),
    ]);
}

pub(crate) fn gazelle_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(128);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_pedestal(&mut elements);
    push_side_details(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: GAZELLE_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: GAZELLE_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: GAZELLE_THEME,
        elements,
    }
}
