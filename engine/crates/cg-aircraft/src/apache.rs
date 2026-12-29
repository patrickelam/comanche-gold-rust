//! AH-64D Apache Longbow.
//!
//! Flight/armament: heavy puncher. Power-to-weight nearly matches the
//! Comanche but a third heavier; slower top end, high ceiling. The M230
//! chain gun trains wide and depresses deep, hits hard, but fires slower
//! than the XM301 class and carries a deep magazine.
//!
//! Cockpit composition from reference photography: green-tinted attack
//! panel, narrow windscreen pillars, dual CRT bezels.

use crate::cockpit::{
    circle, gauge, line, outline, poly, rect, ring, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, max_hellfires_then_rockets, scale, AircraftSpec, CockpitSpec};
use cg_core::VehicleProfile;

pub const ID: &str = "apache";
pub const DISPLAY_NAME: &str = "AH-64D Apache Longbow";

pub fn profile() -> VehicleProfile {
    let store_caps = caps(1200, 76, 16);
    VehicleProfile {
        model_asset: "APACHE.AI",
        // The Apache's gear is fixed, it has no internal weapons bay, and it
        // cannot carry the EFAMS external rail kit.
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Four stub-wing pylons with quad-rail launchers: sixteen
        // always-present hardpoint slots, no EFAMS boundary. The fire
        // alternation walks four pylons instead of the Comanche's two bays.
        base_hardpoints: 16,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        // Geometry mined from apah_bod.3do's attachment table. The chin-gun
        // pivot is attachment 7 (centerline, under the nose); the inner
        // pylons are attachments 5/6 verbatim, and the outer pair is those
        // positions scaled outward 1.6x as an estimate until someone
        // measures the real spacing.
        gun_mount_attachment: [-1, -534537, -633015],
        ordnance_attachments: [
            [-492537, -122335, -555431],
            [487179, -122335, -555431],
            [-788059, -122335, -555431],
            [779486, -122335, -555431],
        ],
        // apah_bod header lower extent, scaled: 11.6 ft of gear/underside depth.
        gear_underside: gear_underside_for_depth(1010743),
        hull_override: Some(25),
        gravity_bias: -1940,
        lift_scale: scale(1.4),
        attitude_spring_rate: 6,
        flapback_onset: 218802,
        flapback_strong_onset: 236012,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.85),
        turbulence_scale: scale(0.85),
        ceiling_altitude: 137992602,
        detection_scale: scale(0.96),
        sensor_range_scale: scale(1.4),
        gun_azimuth_min: -deg(86.0),
        gun_azimuth_max: deg(86.0),
        gun_elevation_min: -deg(60.0),
        gun_elevation_max: deg(11.0),
        cannon_payload: 5,
        cannon_rof_scale: scale(0.8),
        // 30mm-class guns report with the heavier GUN.WAV; 20mm and under
        // keep the stock CANNON.WAV.
        cannon_sound: "GUN.WAV",
        default_cannon_rounds: Some(1200),
        store_caps,
        default_ordnance_loadout: max_hellfires_then_rockets(16, store_caps),
        cannon_fire_control_refresh_period: 1,
        ..VehicleProfile::COMANCHE
    }
}

const ATTACK_GREEN_THEME: CockpitTheme = CockpitTheme {
    black: [5, 7, 8],
    panel_dark: [22, 25, 27],
    panel: [45, 48, 49],
    panel_light: [91, 92, 86],
    edge: [151, 143, 119],
    rubber: [10, 12, 13],
    green: [72, 255, 82],
    green_dim: [18, 126, 43],
    amber: [255, 190, 35],
    red: [220, 48, 34],
    white: [220, 218, 196],
};

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 370,
    left_display: DesignRect::new(148, 330, 124, 122),
    right_display: DesignRect::new(367, 330, 124, 122),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(
            &[(77, 0), (111, 0), (196, 158), (198, 290), (174, 290), (168, 158)],
            PanelDark,
        ),
        poly(
            &[(529, 0), (563, 0), (472, 158), (466, 290), (442, 290), (444, 158)],
            PanelDark,
        ),
        poly(&[(172, 157), (468, 157), (474, 171), (166, 171)], PanelDark),
        CockpitElement::SurfaceNoiseInPolygon {
            points: vec![(77, 0), (111, 0), (196, 158), (198, 290), (174, 290), (168, 158)],
            spacing: 8,
            seed: 0x1e5a11,
            dark: PanelDark,
            light: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: vec![(529, 0), (563, 0), (472, 158), (466, 290), (442, 290), (444, 158)],
            spacing: 8,
            seed: 0x1e5a22,
            dark: PanelDark,
            light: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: vec![(172, 157), (468, 157), (474, 171), (166, 171)],
            spacing: 7,
            seed: 0x1e5a33,
            dark: PanelDark,
            light: Panel,
        },
        thick_line(82, 1, 172, 157, 3, PanelLight),
        thick_line(107, 1, 190, 157, 2, Rubber),
        thick_line(558, 1, 468, 157, 3, PanelLight),
        thick_line(533, 1, 450, 157, 2, Rubber),
        line(178, 158, 462, 158, Edge),
        line(172, 170, 468, 170, Rubber),
        line(176, 171, 178, 285, PanelLight),
        line(194, 171, 196, 285, Rubber),
        line(446, 171, 444, 285, Rubber),
        line(464, 171, 462, 285, PanelLight),
        CockpitElement::RivetLine {
            x0: 94,
            y0: 13,
            x1: 181,
            y1: 149,
            count: 6,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: 546,
            y0: 13,
            x1: 459,
            y1: 149,
            count: 6,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: 186,
            y0: 174,
            x1: 188,
            y1: 270,
            count: 5,
            paint: Edge,
        },
        CockpitElement::RivetLine {
            x0: 454,
            y0: 174,
            x1: 452,
            y1: 270,
            count: 5,
            paint: Edge,
        },
    ]);
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 360),
        (10, 358),
        (20, 355),
        (30, 350),
        (40, 338),
        (50, 328),
        (60, 315),
        (70, 306),
        (80, 298),
        (90, 295),
        (100, 293),
        (110, 292),
        (120, 291),
        (130, 290),
        (140, 290),
        (150, 290),
        (490, 290),
        (500, 290),
        (510, 290),
        (520, 291),
        (530, 292),
        (540, 293),
        (550, 295),
        (560, 298),
        (570, 306),
        (580, 315),
        (590, 328),
        (600, 338),
        (610, 350),
        (620, 355),
        (630, 358),
        (640, 360),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 14 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let inset: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 19 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: inset.clone(),
        paint: PanelDark,
    });
    for pair in contour[..32].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 45 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel,
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: inset,
            spacing: 10,
            seed: 0x41a7_c0c1,
            dark: PanelDark,
            light: Panel,
        },
        poly(&[(292, 337), (348, 337), (354, 540), (286, 540)], PanelDark),
        line(292, 337, 286, 520, Edge),
        line(348, 337, 354, 520, Edge),
        poly(&[(0, 395), (86, 366), (123, 540), (0, 540)], PanelDark),
        poly(&[(640, 395), (554, 366), (517, 540), (640, 540)], PanelDark),
        line(0, 366, 640, 366, Rubber),
    ]);
    for (x, y) in [(37, 356), (91, 309), (549, 309), (603, 356)] {
        elements.push(circle(x, y, 3, Edge));
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(156, 296, 274, 319, Panel),
        outline(156, 296, 274, 319, Edge),
        CockpitElement::HazardStripes {
            x0: 164,
            y0: 300,
            x1: 213,
            y1: 311,
        },
        CockpitElement::HazardStripes {
            x0: 218,
            y0: 300,
            x1: 267,
            y1: 311,
        },
        rect(165, 313, 193, 318, Black),
        rect(201, 313, 229, 318, Black),
        rect(237, 313, 265, 318, Black),
        rect(310, 296, 493, 319, Rubber),
        outline(310, 296, 493, 319, Edge),
        rect(319, 300, 484, 315, Black),
        circle(523, 316, 17, Black),
        ring(523, 316, 17, Edge),
        line(523, 316, 532, 306, PanelLight),
        circle(287, 316, 8, Black),
        ring(287, 316, 8, Edge),
    ]);
    for index in 0..4 {
        let y = 350 + index * 28;
        elements.extend([
            rect(309, y, 331, y + 16, Black),
            outline(309, y, 331, y + 16, Edge),
            rect(
                315,
                y + 3,
                325,
                y + 8,
                if index == 1 { Red } else { GreenDim },
            ),
        ]);
    }
}

fn push_side_equipment(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        CockpitElement::HazardStripes {
            x0: 0,
            y0: 385,
            x1: 39,
            y1: 415,
        },
        gauge(94, 358, 20, -0.8),
        gauge(80, 427, 22, 0.5),
        rect(34, 341, 67, 362, Black),
        outline(34, 341, 67, 362, Edge),
        rect(41, 346, 60, 357, PanelDark),
        circle(44, 457, 9, Black),
        ring(44, 457, 9, Edge),
        circle(84, 463, 9, Black),
        ring(84, 463, 9, Edge),
        CockpitElement::AttitudeGauge { cx: 565, cy: 374 },
        gauge(550, 435, 25, -2.2),
        gauge(608, 435, 25, 2.6),
        rect(603, 383, 638, 406, Black),
        outline(603, 383, 638, 406, Edge),
        rect(611, 390, 630, 400, PanelDark),
    ]);
}

/// Build the Apache decorative plan. The two display rectangles are
/// referenced from `COCKPIT_LAYOUT`, keeping the visible bezel construction
/// pinned to the live-MFD contract instead of duplicating coordinates.
pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(128);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_center_console(&mut elements);
    push_side_equipment(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
        CockpitElement::StaticText {
            center_x: 395,
            y: 300,
            text: "VHF:124.35  UHF:445.2",
            paint: Paint::Green,
        },
        CockpitElement::StaticText {
            center_x: 395,
            y: 309,
            text: "05:00:03",
            paint: Paint::Green,
        },
        CockpitElement::StaticText {
            center_x: 320,
            y: 469,
            text: "A/S",
            paint: Paint::GreenDim,
        },
    ]);
    CockpitPlan {
        theme: ATTACK_GREEN_THEME,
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
