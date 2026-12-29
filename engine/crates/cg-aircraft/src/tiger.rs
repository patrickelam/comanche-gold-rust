//! Eurocopter Tiger.
//!
//! Flight/armament: the modern lightweight. Best power-to-weight after the
//! Cobra, genuinely agile, but the lowest service ceiling of the western
//! types and a light stores fit (8 ATGMs). Trigun-era Tigers carry the
//! Osiris mast-mounted sight: a genuinely modern sensor fit, second only
//! to the Apache's Longbow in the roster. The Tiger's ATGM fit is real
//! (HOT/Trigat class); hellfire access stands. The GIAT 30 is a 30mm-class
//! gun: heavier report.
//!
//! Cockpit composition from reference photography: a wide curved black
//! instrument panel under a continuous glareshield lip, twin dominant MFDs
//! with dense button columns, keypad consoles sweeping down the sides, and
//! a faceted angular windshield frame. Green-on-black avionics accents with
//! yellow edging, typical of the Tiger's NVG-compatible lighting.

use crate::cockpit::{
    circle, gauge, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, max_hellfires_then_rockets, scale, AircraftSpec, CockpitSpec};
use cg_core::VehicleProfile;

pub const ID: &str = "tiger";
pub const DISPLAY_NAME: &str = "Eurocopter Tiger";

pub fn profile() -> VehicleProfile {
    let store_caps = caps(450, 44, 8);
    VehicleProfile {
        model_asset: "TIGER.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        base_hardpoints: 12,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(18),
        // tigh_bod.3do: chin-turret attachment 7, pylon pair 5/6, outers estimated.
        gun_mount_attachment: [-4696, -866770, -658124],
        ordnance_attachments: [
            [-366934, -195982, -471927],
            [379872, -195982, -471927],
            [-587094, -195982, -471927],
            [607795, -195982, -471927],
        ],
        // tigh_bod header lower extent: 12.3 ft.
        gear_underside: gear_underside_for_depth(1073422),
        gravity_bias: -1816,
        lift_scale: scale(1.6),
        cyclic_gain: 117965,
        pedal_gain: 3942,
        flapback_onset: 228421,
        flapback_strong_onset: 246386,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(1.05),
        ceiling_altitude: 86738207,
        detection_scale: scale(0.93),
        sensor_range_scale: scale(1.32),
        gun_azimuth_min: -deg(90.0),
        gun_azimuth_max: deg(90.0),
        gun_elevation_min: -deg(25.0),
        gun_elevation_max: deg(28.0),
        cannon_payload: 4,
        cannon_sound: "GUN.WAV",
        store_caps,
        default_ordnance_loadout: max_hellfires_then_rockets(12, store_caps),
        cannon_fire_control_refresh_period: 1,
        ..VehicleProfile::COMANCHE
    }
}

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

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 340,
    left_display: DesignRect::new(150, 302, 160, 108),
    right_display: DesignRect::new(330, 302, 160, 108),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Wide open curved windscreen like the reference (tiger2): slim curved
    // side pillars sweeping down-inward, no center post and no brow
    // crossbar - the greenhouse opens over the panel exactly like the
    // Cobra-family curved canopy does.
    elements.extend([
        poly(
            &[
                (96, 0),
                (128, 58),
                (152, 118),
                (178, 184),
                (206, 250),
                (226, 310),
                (200, 310),
                (178, 246),
                (150, 180),
                (124, 116),
                (102, 56),
                (78, 0),
            ],
            PanelDark,
        ),
        poly(
            &[
                (544, 0),
                (512, 58),
                (488, 118),
                (462, 184),
                (434, 250),
                (414, 310),
                (440, 310),
                (462, 246),
                (490, 180),
                (516, 116),
                (538, 56),
                (562, 0),
            ],
            PanelDark,
        ),
        thick_line(94, 0, 124, 58, 4, Rubber),
        thick_line(124, 58, 174, 184, 4, Rubber),
        thick_line(174, 184, 221, 310, 4, Rubber),
        thick_line(546, 0, 516, 58, 4, Rubber),
        thick_line(516, 58, 466, 184, 4, Rubber),
        thick_line(466, 184, 419, 310, 4, Rubber),
    ]);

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

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(192);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_glareshield(&mut elements);
    push_side_avionics(&mut elements);
    push_center_console(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: TIGER_THEME,
        elements,
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    sort_order: None,
    preview_zoom: 140,
    preview_raise: 20,
    profile,
    cockpit: Some(CockpitSpec {
        layout: COCKPIT_LAYOUT,
        build_plan: cockpit_plan,
    }),
};
