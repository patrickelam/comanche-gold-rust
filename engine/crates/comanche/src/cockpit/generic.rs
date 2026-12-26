//! Shared placeholder cockpit composition for airframes without a bespoke
//! panel design yet.
//!
//! Every new flyable helicopter gets its own profile module so the artwork
//! can be developed per aircraft, but until one is designed the module
//! delegates to this parameterized composition: angled canopy pillars, a
//! panel shell hugging the layout's world aperture, display bezels pinned
//! to the layout contract, a few gauges, and the airframe label. The
//! composition is intentionally simple - it is scaffolding to fly with,
//! not a finished cockpit.

use super::canvas::Paint;
use super::plan::{CockpitElement, CockpitLayout, CockpitPlan, DesignRect};
use super::canvas::CockpitTheme;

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

/// Build the generic placeholder plan for one airframe. `label` is baked
/// into the center console; `seed` varies the panel surface noise so the
/// placeholder skins do not all share one noise field.
pub(crate) fn generic_plan(
    layout: &CockpitLayout,
    theme: CockpitTheme,
    label: &'static str,
    seed: u32,
) -> CockpitPlan {
    use Paint::*;
    let width = layout.design_width;
    let height = layout.design_height;
    let horizon = layout.world_bottom;
    let center = width / 2;

    let mut elements = Vec::with_capacity(64);

    // Canopy pillars: two angled frame members meeting the panel corners,
    // a center windscreen post, and the overhead glareshield lip.
    let pillar_top = width / 8;
    elements.extend([
        poly(
            &[
                (pillar_top, 0),
                (pillar_top + 34, 0),
                (width / 3, horizon - 96),
                (width / 3 + 2, horizon),
                (width / 3 - 24, horizon),
                (width / 3 - 28, horizon - 96),
            ],
            PanelDark,
        ),
        poly(
            &[
                (width - pillar_top - 34, 0),
                (width - pillar_top, 0),
                (width - width / 3 + 28, horizon - 96),
                (width - width / 3 + 24, horizon),
                (width - width / 3 - 2, horizon),
                (width - width / 3, horizon - 96),
            ],
            PanelDark,
        ),
        poly(
            &[(0, 0), (width, 0), (width, 10), (0, 10)],
            Rubber,
        ),
        CockpitElement::ThickLine {
            x0: center,
            y0: 0,
            x1: center,
            y1: horizon,
            thickness: 6,
            paint: PanelDark,
        },
        CockpitElement::RivetLine {
            x0: pillar_top + 18,
            y0: 14,
            x1: width / 3 - 12,
            y1: horizon - 60,
            count: 5,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: width - pillar_top - 18,
            y0: 14,
            x1: width - width / 3 + 12,
            y1: horizon - 60,
            count: 5,
            paint: Edge,
        },
    ]);

    // Panel shell: a shallow contour filling everything below the world
    // aperture, textured with per-airframe noise.
    let contour = [
        (0, horizon + 24),
        (width / 10, horizon + 10),
        (width / 4, horizon + 2),
        (center - 60, horizon),
        (center + 60, horizon),
        (width - width / 4, horizon + 2),
        (width - width / 10, horizon + 10),
        (width, horizon + 24),
        (width, height + 60),
        (0, height + 60),
    ];
    elements.extend([
        poly(&contour, Rubber),
        {
            let inset: Vec<(i32, i32)> = contour
                .iter()
                .map(|&(x, y)| (x, if y < height { y + 7 } else { y }))
                .collect();
            CockpitElement::FillPolygon {
                points: inset,
                paint: Panel,
            }
        },
        CockpitElement::SurfaceNoise {
            x0: 0,
            y0: horizon + 4,
            x1: width - 1,
            y1: height + 40,
            spacing: 11,
            seed,
            dark: PanelDark,
            light: PanelLight,
        },
    ]);

    // Center console strip between the displays carrying the airframe
    // label and a standby attitude reference.
    let console_top = horizon + 16;
    elements.extend([
        rect(center - 32, console_top, center + 32, height - 8, PanelDark),
        outline(center - 32, console_top, center + 32, height - 8, Edge),
        CockpitElement::AttitudeGauge {
            cx: center,
            cy: console_top + 44,
        },
        CockpitElement::StaticText {
            center_x: center,
            y: console_top + 92,
            text: label,
            paint: Green,
        },
    ]);

    // Flanking standby gauges outside the display pair.
    let gauge_y = horizon + 52;
    for (cx, needle) in [(40, -0.8f32), (96, 0.6), (width - 96, 2.2), (width - 40, -2.4)] {
        elements.push(CockpitElement::Gauge {
            cx,
            cy: gauge_y,
            radius: 18,
            needle_angle: needle,
        });
    }

    // Display bezels are pinned to the layout contract - the transparent
    // holes and the live MFD rectangles can never drift apart.
    for display in [layout.left_display, layout.right_display] {
        elements.push(CockpitElement::DisplayBezel { display });
    }

    CockpitPlan { theme, elements }
}

/// The shared placeholder layout every unscaffolded airframe starts from:
/// a mid-height world aperture over two square displays in the lower half
/// of the design frame. Aircraft modules copy this constant and adjust it
/// when their real panel geometry gets designed.
pub(crate) const PLACEHOLDER_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 300,
    left_display: DesignRect::new(141, 322, 138, 136),
    right_display: DesignRect::new(360, 322, 138, 136),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: super::plan::PanelExtension::RepeatBottomRow,
};

/// Western gray-green cockpit interior, the baseline placeholder theme.
pub(crate) const WESTERN_THEME: CockpitTheme = CockpitTheme {
    black: [5, 7, 8],
    panel_dark: [24, 27, 26],
    panel: [48, 52, 50],
    panel_light: [92, 96, 90],
    edge: [148, 142, 120],
    rubber: [10, 12, 13],
    green: [72, 255, 82],
    green_dim: [18, 126, 43],
    amber: [255, 190, 35],
    red: [220, 48, 34],
    white: [220, 218, 196],
};

/// Soviet turquoise cockpit interior - the Mi-8/24/28 and Ka-50 families
/// famously use blue-green anti-glare panel paint rather than the western
/// gray-green.
pub(crate) const SOVIET_THEME: CockpitTheme = CockpitTheme {
    black: [4, 8, 9],
    panel_dark: [18, 44, 46],
    panel: [36, 84, 86],
    panel_light: [72, 128, 128],
    edge: [132, 150, 138],
    rubber: [8, 14, 15],
    green: [72, 255, 82],
    green_dim: [18, 126, 43],
    amber: [255, 190, 35],
    red: [220, 48, 34],
    white: [210, 214, 200],
};
