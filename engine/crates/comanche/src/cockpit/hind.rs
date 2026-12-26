//! Mil Mi-24 Hind cockpit profile.
//!
//! Original composition from cockpit reference photography of the pilot's
//! rear cockpit: dense Soviet analog instrumentation on turquoise enamel,
//! a small weapons display at the top center of the panel, a large
//! multi-function screen dominating the right half, heavy rounded oval
//! canopy framing, and the central stick rising in front of the gauge
//! cluster. The live display apertures follow the reference layout: the
//! small center screen and the big right screen.

use super::canvas::{CockpitTheme, Paint};
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect, PanelExtension};

const HIND_THEME: CockpitTheme = CockpitTheme {
    black: [4, 8, 9],
    panel_dark: [0, 80, 66],
    panel: [0, 170, 150],
    panel_light: [60, 220, 190],
    edge: [152, 158, 150],
    rubber: [8, 10, 11],
    green: [92, 255, 106],
    green_dim: [19, 126, 50],
    amber: [255, 190, 38],
    red: [230, 52, 34],
    white: [224, 226, 210],
};

pub(crate) const HIND_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 320,
    left_display: DesignRect::new(272, 302, 100, 80),
    right_display: DesignRect::new(426, 296, 140, 106),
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

/// Approximate a heavy rounded canopy member as a chain of thick segments.
fn curved_member(
    elements: &mut Vec<CockpitElement>,
    points: &[(i32, i32)],
    thickness: i32,
    paint: Paint,
) {
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(thick_line(x0, y0, x1, y1, thickness, paint));
    }
}

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The classic oval front: two heavy rounded bows arc in from the lower
    // corners and sweep over the top, converging toward the center post.
    // Multi-segment chains approximate the curve of the cast frames.
    curved_member(
        elements,
        &[(0, 230), (14, 150), (44, 84), (96, 38), (168, 8), (240, 0)],
        11,
        Rubber,
    );
    curved_member(
        elements,
        &[(640, 230), (626, 150), (596, 84), (544, 38), (472, 8), (400, 0)],
        11,
        Rubber,
    );
    // Center post dividing the front panes, running down into the brow.
    elements.push(thick_line(320, 0, 320, 262, 7, Rubber));
    // Lower windshield corners: diagonal members closing the side panes.
    curved_member(elements, &[(0, 320), (26, 290), (66, 272)], 8, Rubber);
    curved_member(elements, &[(640, 320), (614, 290), (574, 272)], 8, Rubber);
    // Windshield wiper parked vertically along the center post.
    elements.extend([
        line(326, 30, 326, 96, Rubber),
        circle(322, 28, 4, Rubber),
        circle(322, 28, 2, Edge),
    ]);
    // Frame bolts along the bows.
    for (x, y) in [
        (30, 116),
        (70, 56),
        (130, 22),
        (610, 116),
        (570, 56),
        (510, 22),
        (320, 60),
        (320, 140),
        (320, 220),
    ] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The panel top is a gentle arch - highest across the middle where the
    // flight cluster crowds up under the brow, easing down toward the
    // wraparound side consoles.
    let contour = [
        (0, 322),
        (40, 312),
        (90, 300),
        (150, 290),
        (220, 284),
        (320, 282),
        (420, 284),
        (490, 290),
        (550, 300),
        (600, 312),
        (640, 322),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 9 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 18 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel.clone(),
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: main_panel,
            spacing: 8,
            seed: 0x4124_d00d,
            dark: PanelDark,
            light: PanelLight,
        },
    ]);
    for pair in contour[..11].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
}

fn push_brow(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The padded coaming arching over the center of the panel - dark
    // vinyl, slightly overhanging the flight cluster.
    elements.extend([
        poly(
            &[
                (176, 288),
                (240, 276),
                (320, 272),
                (400, 276),
                (464, 288),
                (470, 300),
                (400, 290),
                (320, 286),
                (240, 290),
                (170, 300),
            ],
            Rubber,
        ),
        line(240, 281, 400, 281, PanelDark),
    ]);
}

fn push_flight_cluster(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The dense round-gauge cluster center-left of the small screen: the
    // classic Soviet six-plus packed tight, with the smaller engine and
    // navigation dials filling the gaps around them.
    for row in 0..3 {
        for column in 0..3 {
            let x = 140 + column * 54;
            let y = 330 + row * 46;
            elements.push(gauge(x, y, 20, 0.4 + (row * 3 + column) as f32 * 0.7));
        }
    }
    for row in 0..2 {
        for column in 0..2 {
            let x = 168 + column * 60;
            let y = 478 + row * 34;
            elements.push(gauge(x, y, 13, 1.2 + (row * 2 + column) as f32 * 0.8));
        }
    }
    // Warning-light strip above the cluster: two rows of small square
    // annunciators in the Soviet mosaic style.
    elements.extend([rect(108, 296, 260, 318, PanelDark), outline(108, 296, 260, 318, Edge)]);
    for row in 0..2 {
        for column in 0..10 {
            let x = 114 + column * 15;
            let y = 299 + row * 10;
            // Most annunciator cells sit dark until the lamp fires; only a
            // scattered few glow, dim rather than saturated.
            let paint = match (row * 10 + column) % 7 {
                0 => Red,
                3 => Amber,
                _ => PanelDark,
            };
            elements.push(rect(x, y, x + 11, y + 7, paint));
        }
    }
}

fn push_small_screen_surround(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Boxy CRT surround for the small center screen: a shallow hood above
    // and rotary control knobs flanking the bezel.
    let d = HIND_LAYOUT.left_display;
    elements.extend([
        rect(d.x - 18, d.y - 14, d.x + d.w + 18, d.y - 2, PanelDark),
        circle(d.x - 10, d.y + d.h + 12, 5, Rubber),
        circle(d.x + d.w + 10, d.y + d.h + 12, 5, Rubber),
        circle(d.x - 10, d.y + d.h + 12, 2, Edge),
        circle(d.x + d.w + 10, d.y + d.h + 12, 2, Edge),
    ]);
}

fn push_right_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The angled right side panel below the big screen: four round engine
    // gauges in a diamond cluster over rows of rectangular switch banks.
    elements.push(poly(&[(560, 410), (640, 396), (640, 540), (530, 540)], PanelDark));
    for (cx, cy) in [(590, 438), (620, 438), (590, 470), (620, 470)] {
        elements.push(gauge(cx, cy, 13, 0.9 + (cx + cy) as f32 * 0.01));
    }
    for row in 0..3 {
        for column in 0..3 {
            let x = 552 + column * 28;
            let y = 496 + row * 16;
            elements.extend([
                rect(x, y, x + 20, y + 10, Black),
                outline(x, y, x + 20, y + 10, PanelLight),
            ]);
        }
    }
}

fn push_left_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The left vertical console: dense rows of toggle switch banks with
    // the red safety-lever accents the reference shows along its edge.
    elements.push(poly(&[(0, 330), (80, 316), (108, 540), (0, 540)], Panel));
    for row in 0..6 {
        for column in 0..2 {
            let x = 14 + column * 38;
            let y = 348 + row * 28;
            elements.extend([
                rect(x, y, x + 28, y + 16, Black),
                outline(x, y, x + 28, y + 16, PanelLight),
                circle(x + 8, y + 8, 2, White),
                circle(x + 18, y + 8, 2, White),
            ]);
        }
    }
    elements.extend([
        rect(78, 340, 90, 420, Red),
        outline(78, 340, 90, 420, Rubber),
        circle(84, 348, 3, Rubber),
    ]);
}

fn push_stick(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The center stick rising in front of the panel: boot at the base, the
    // long column, and the wide Soviet grip with its trim hat and trigger
    // detents.
    elements.extend([
        // Boot: concentric rubber rings at the floor of the panel.
        circle(322, 506, 26, Rubber),
        CockpitElement::Ring {
            cx: 322,
            cy: 506,
            radius: 26,
            paint: Black,
        },
        CockpitElement::Ring {
            cx: 322,
            cy: 506,
            radius: 17,
            paint: Black,
        },
        // Column leaning slightly toward the pilot.
        thick_line(322, 510, 316, 424, 14, Rubber),
        // Grip: the wide Soviet fist-grip with its stepped head.
        poly(
            &[(302, 434), (332, 428), (338, 396), (328, 386), (310, 390), (300, 410)],
            Black,
        ),
        poly(&[(310, 392), (328, 388), (332, 398), (312, 402)], PanelDark),
        circle(316, 408, 5, PanelDark),
        circle(324, 418, 3, Red),
    ]);
}

fn push_pedestal(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Low pedestal strip between the stick base and the small screen:
    // rectangular system control boxes stacked across the center bottom.
    for column in 0..3 {
        let x = 382 + column * 62;
        elements.extend([
            rect(x, 418, x + 52, 478, PanelDark),
            outline(x, 418, x + 52, 478, Edge),
        ]);
        for row in 0..3 {
            for lamp in 0..3 {
                let paint = if (row + lamp + column) % 4 == 0 { GreenDim } else { Black };
                elements.push(circle(x + 10 + lamp * 14, 430 + row * 16, 4, paint));
            }
        }
    }
}

pub(crate) fn hind_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(256);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_brow(&mut elements);
    push_flight_cluster(&mut elements);
    push_small_screen_surround(&mut elements);
    push_right_console(&mut elements);
    push_left_console(&mut elements);
    push_pedestal(&mut elements);
    push_stick(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: HIND_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: HIND_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: HIND_THEME,
        elements,
    }
}
