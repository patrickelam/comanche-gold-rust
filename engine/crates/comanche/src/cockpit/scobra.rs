//! AH-1W Super Cobra cockpit profile.
//!
//! First-pass original composition using the airframe's 3DO canopy geometry:
//! a narrow faceted greenhouse, paired center windscreen posts, angular side
//! pillars, and an analog-dominant rear-cockpit panel. The two live display
//! apertures remain part of the layout contract even though the historical
//! aircraft was predominantly analog.

use super::canvas::{CockpitTheme, Paint};
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect, PanelExtension};

const COBRA_THEME: CockpitTheme = CockpitTheme {
    black: [4, 6, 7],
    panel_dark: [20, 24, 23],
    panel: [42, 47, 44],
    panel_light: [88, 91, 80],
    edge: [146, 137, 108],
    rubber: [8, 11, 12],
    green: [72, 255, 82],
    green_dim: [18, 126, 43],
    amber: [255, 190, 35],
    red: [220, 48, 34],
    white: [220, 218, 196],
};

pub(crate) const SCOBRA_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 360,
    left_display: DesignRect::new(72, 338, 128, 114),
    right_display: DesignRect::new(440, 338, 128, 114),
    rotor_instrument_fill_height: true,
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
            &[(88, 0), (121, 0), (213, 166), (226, 296), (199, 296), (188, 170)],
            PanelDark,
        ),
        poly(
            &[(519, 0), (552, 0), (452, 170), (441, 296), (414, 296), (427, 166)],
            PanelDark,
        ),
        poly(&[(188, 158), (452, 158), (461, 174), (179, 174)], PanelDark),
        poly(&[(224, 170), (249, 170), (304, 296), (281, 296)], PanelDark),
        poly(&[(391, 170), (416, 170), (359, 296), (336, 296)], PanelDark),
        poly(&[(286, 169), (303, 169), (303, 300), (286, 300)], PanelDark),
        poly(&[(337, 169), (354, 169), (354, 300), (337, 300)], PanelDark),
        thick_line(103, 2, 194, 160, 3, PanelLight),
        thick_line(537, 2, 446, 160, 3, PanelLight),
        thick_line(191, 165, 449, 165, 2, Rubber),
        thick_line(244, 174, 294, 292, 2, Rubber),
        thick_line(396, 174, 346, 292, 2, Rubber),
        line(295, 174, 295, 292, PanelLight),
        line(345, 174, 345, 292, PanelLight),
        line(303, 174, 303, 292, Rubber),
        line(337, 174, 337, 292, Rubber),
        CockpitElement::RivetLine {
            x0: 109,
            y0: 15,
            x1: 200,
            y1: 151,
            count: 6,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: 531,
            y0: 15,
            x1: 440,
            y1: 151,
            count: 6,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: 238,
            y0: 184,
            x1: 287,
            y1: 284,
            count: 5,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: 402,
            y0: 184,
            x1: 353,
            y1: 284,
            count: 5,
            paint: Edge,
        },
    ]);
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 350),
        (15, 348),
        (35, 341),
        (60, 328),
        (90, 312),
        (120, 301),
        (150, 295),
        (490, 295),
        (520, 301),
        (550, 312),
        (580, 328),
        (605, 341),
        (625, 348),
        (640, 350),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 13 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let inset: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 18 } else { y }))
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
        .map(|&(x, y)| (x, if y < 500 { y + 40 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel,
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: inset,
            spacing: 9,
            seed: 0x5c0b_a11,
            dark: PanelDark,
            light: Panel,
        },
        poly(&[(214, 313), (426, 313), (418, 540), (222, 540)], PanelDark),
        line(214, 313, 222, 520, Edge),
        line(426, 313, 418, 520, Edge),
        poly(&[(0, 386), (54, 356), (92, 540), (0, 540)], PanelDark),
        poly(&[(640, 386), (586, 356), (548, 540), (640, 540)], PanelDark),
        line(0, 356, 640, 356, Rubber),
    ]);
    for (x, y) in [(34, 358), (111, 315), (529, 315), (606, 358)] {
        elements.push(circle(x, y, 3, Edge));
    }
}

fn push_center_instruments(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(218, 309, 422, 337, Panel),
        outline(218, 309, 422, 337, Edge),
        gauge(247, 324, 13, -0.7),
        gauge(294, 324, 13, 0.4),
        gauge(346, 324, 13, 1.1),
        gauge(393, 324, 13, 2.4),
        rect(308, 315, 332, 333, Black),
        outline(308, 315, 332, 333, Edge),
        gauge(270, 376, 27, -0.4),
        gauge(370, 376, 27, 0.8),
        gauge(270, 437, 27, 1.7),
        gauge(370, 437, 27, -2.0),
        circle(320, 377, 8, Black),
        ring(320, 377, 8, Edge),
        circle(320, 405, 8, Black),
        ring(320, 405, 8, Edge),
        circle(320, 433, 8, Black),
        ring(320, 433, 8, Edge),
        rect(304, 454, 336, 468, Black),
        outline(304, 454, 336, 468, Edge),
    ]);
    for index in 0..3 {
        let y = 348 + index * 32;
        elements.extend([
            rect(214, y, 232, y + 15, Black),
            outline(214, y, 232, y + 15, Edge),
            rect(408, y, 426, y + 15, Black),
            outline(408, y, 426, y + 15, Edge),
        ]);
    }
}

fn push_side_equipment(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        CockpitElement::HazardStripes {
            x0: 8,
            y0: 386,
            x1: 48,
            y1: 414,
        },
        gauge(38, 438, 19, -0.9),
        rect(12, 337, 54, 361, Black),
        outline(12, 337, 54, 361, Edge),
        rect(19, 344, 47, 354, PanelDark),
        rect(586, 337, 628, 361, Black),
        outline(586, 337, 628, 361, Edge),
        rect(593, 344, 621, 354, PanelDark),
        gauge(602, 438, 19, 2.3),
    ]);
    for index in 0..4 {
        let y = 421 + index * 13;
        elements.extend([
            rect(9, y, 28, y + 7, Black),
            outline(9, y, 28, y + 7, Edge),
            rect(612, y, 631, y + 7, Black),
            outline(612, y, 631, y + 7, Edge),
        ]);
    }
}

pub(crate) fn scobra_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(128);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_center_instruments(&mut elements);
    push_side_equipment(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: SCOBRA_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: SCOBRA_LAYOUT.right_display,
        },
        CockpitElement::StaticText {
            center_x: 320,
            y: 315,
            text: "AH-1W",
            paint: Paint::GreenDim,
        },
    ]);
    CockpitPlan {
        theme: COBRA_THEME,
        elements,
    }
}
