//! Werewolf cockpit profile.
//!
//! Original composition for the fictional stealth helicopter: angular
//! faceted canopy frames converging toward the brow like an F-117-style
//! flat-pane greenhouse, a dark faceted instrument slab, and green-lit
//! avionics. The two live displays sit deep in the center slab with small
//! auxiliary panels angled toward the pilot.

use super::canvas::{CockpitTheme, Paint};
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect, PanelExtension};

const WEREWOLF_THEME: CockpitTheme = CockpitTheme {
    black: [4, 5, 7],
    panel_dark: [17, 20, 24],
    panel: [36, 41, 47],
    panel_light: [82, 88, 96],
    edge: [140, 146, 150],
    rubber: [7, 8, 10],
    green: [110, 255, 100],
    green_dim: [24, 128, 46],
    amber: [255, 196, 40],
    red: [226, 50, 36],
    white: [218, 220, 208],
};

pub(crate) const WEREWOLF_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 350,
    left_display: DesignRect::new(180, 316, 130, 100),
    right_display: DesignRect::new(330, 316, 130, 100),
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

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Stealthy faceted greenhouse: strong flat-plane edges converging
    // toward the brow center, zigzag pane joints, heavy lower sill angles.
    elements.extend([
        thick_line(6, 210, 100, 70, 8, Rubber),
        thick_line(100, 70, 210, 0, 7, Rubber),
        thick_line(634, 210, 540, 70, 8, Rubber),
        thick_line(540, 70, 430, 0, 7, Rubber),
        thick_line(100, 70, 320, 96, 5, Rubber),
        thick_line(540, 70, 320, 96, 5, Rubber),
        thick_line(319, 0, 320, 96, 5, Rubber),
    ]);
    for (x, y) in [(64, 128), (150, 36), (576, 128), (490, 36), (320, 48), (210, 82), (430, 82)] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Faceted slab: straight-edged angular shoulders rather than curves.
    let contour = [
        (0, 372),
        (40, 362),
        (90, 346),
        (130, 330),
        (180, 318),
        (460, 318),
        (510, 330),
        (550, 346),
        (600, 362),
        (640, 372),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 11 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 26 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel.clone(),
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: main_panel,
            spacing: 9,
            seed: 0x3e12_e01f,
            dark: Black,
            light: PanelDark,
        },
    ]);
    for pair in contour[..10].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
}

fn push_faceted_trim(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Angular facet seams across the slab echoing the stealth shaping.
    elements.extend([
        line(60, 368, 180, 420, Rubber),
        line(580, 368, 460, 420, Rubber),
        line(180, 420, 460, 420, Rubber),
        poly(
            &[
                (150, 308),
                (490, 308),
                (516, 320),
                (524, 334),
                (512, 340),
                (494, 324),
                (484, 318),
                (156, 318),
                (146, 324),
                (128, 340),
                (116, 334),
                (124, 320),
            ],
            Rubber,
        ),
    ]);
}

fn push_side_panels(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Angled auxiliary panels canted toward the pilot on either side of
    // the displays, plus dense edge consoles.
    elements.extend([
        poly(&[(92, 330), (168, 322), (168, 420), (92, 440)], PanelDark),
        outline(92, 330, 168, 420, Edge),
        poly(&[(548, 330), (472, 322), (472, 420), (548, 440)], PanelDark),
        outline(472, 330, 548, 420, Edge),
    ]);
    for row in 0..4 {
        for column in 0..2 {
            let lx = 104 + column * 30;
            let rx = 484 + column * 30;
            let y = 340 + row * 20;
            elements.extend([
                rect(lx, y, lx + 20, y + 11, Black),
                outline(lx, y, lx + 20, y + 11, GreenDim),
                rect(rx, y, rx + 20, y + 11, Black),
                outline(rx, y, rx + 20, y + 11, GreenDim),
            ]);
        }
    }
    elements.extend([
        poly(&[(0, 390), (58, 366), (100, 540), (0, 540)], PanelDark),
        poly(&[(640, 390), (582, 366), (540, 540), (640, 540)], PanelDark),
    ]);
    for row in 0..4 {
        for column in 0..2 {
            let lx = 18 + column * 26;
            let rx = 572 + column * 26;
            let y = 400 + row * 22;
            elements.extend([
                rect(lx, y, lx + 17, y + 10, Black),
                outline(lx, y, lx + 17, y + 10, PanelLight),
                rect(rx, y, rx + 17, y + 10, Black),
                outline(rx, y, rx + 17, y + 10, PanelLight),
            ]);
        }
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(&[(240, 424), (400, 424), (414, 540), (226, 540)], PanelDark),
        line(240, 424, 226, 520, Edge),
        line(400, 424, 414, 520, Edge),
    ]);
    for row in 0..3 {
        for column in 0..5 {
            let x = 254 + column * 28;
            let y = 432 + row * 15;
            elements.extend([
                rect(x, y, x + 19, y + 9, Black),
                outline(x, y, x + 19, y + 9, if row == 0 { GreenDim } else { PanelLight }),
            ]);
        }
    }
    elements.extend([
        circle(320, 500, 14, Black),
        CockpitElement::Ring {
            cx: 320,
            cy: 500,
            radius: 14,
            paint: Rubber,
        },
        poly(
            &[(314, 488), (326, 488), (330, 512), (336, 540), (304, 540), (310, 512)],
            Rubber,
        ),
    ]);
}

pub(crate) fn werewolf_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(192);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_faceted_trim(&mut elements);
    push_side_panels(&mut elements);
    push_center_console(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: WEREWOLF_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: WEREWOLF_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: WEREWOLF_THEME,
        elements,
    }
}
