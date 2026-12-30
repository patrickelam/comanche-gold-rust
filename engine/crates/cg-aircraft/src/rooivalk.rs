//! Denel Rooivalk.
//!
//! Flight/armament: power-rich at typical mission weight, best hot-and-high
//! hover performance of the class. Full Mokopa/rocket stores capacity: the
//! Mokopa-class ATGM fit uses the beam-riding behavior and can fill every
//! station, with rockets remaining the default.
//!
//! Cockpit composition from reference photography: a wide continuous
//! glareshield hood spanning the panel, two dominant landscape MFDs with
//! dense bezel buttons, a striped warning/caution annunciator block on the
//! left, a row of small analog standby gauges below the displays, and a
//! clock plus backlit keypad on the right. The windscreen is a wide curved
//! single-piece canopy with slim side pillars.

use crate::cockpit::{
    circle, line, outline, poly, rect, ring, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, AircraftSpec, CockpitSpec};
use cg_core::VehicleProfile;

pub const ID: &str = "rooivalk";
pub const DISPLAY_NAME: &str = "Denel Rooivalk";

pub fn profile() -> VehicleProfile {
    let store_caps = caps(700, 76, 16);
    VehicleProfile {
        model_asset: "ROOIVALK.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        base_hardpoints: 16,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(20),
        // robh_bod.3do: chin-gun attachment 7, pylon pair 5/6, outers estimated.
        gun_mount_attachment: [0, -1057697, -951247],
        ordnance_attachments: [
            [-610220, 16056, -689537],
            [607267, 16056, -689537],
            [-976352, 16056, -689537],
            [971627, 16056, -689537],
        ],
        // robh_bod header lower extent: 16.9 ft - deep belly/gear geometry.
        gear_underside: gear_underside_for_depth(1480963),
        gravity_bias: -1630,
        lift_scale: scale(1.55),
        cyclic_gain: 113050,
        pedal_gain: 3763,
        flapback_onset: 226016,
        flapback_strong_onset: 243792,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.95),
        turbulence_scale: scale(0.95),
        ceiling_altitude: 132078633,
        detection_scale: scale(0.97),
        sensor_range_scale: scale(1.05),
        gun_azimuth_min: -deg(90.0),
        gun_azimuth_max: deg(90.0),
        gun_elevation_min: -deg(40.0),
        gun_elevation_max: deg(20.0),
        cannon_rof_scale: scale(1.2),
        // Mokopa-class anti-tank missiles map onto the manual beam-riding
        // behavior: continuous aim, no target-object memory.
        beam_riding_atgm: true,
        store_caps,
        // ATGMs are available up to the full sixteen-station fit, but the
        // default stays the rocket-heavy attack loadout.
        default_ordnance_loadout: Some(cg_core::OrdnanceLoadout {
            rockets: 64,
            stingers: 0,
            hellfires: 0,
        }),
        cannon_fire_control_refresh_period: 1,
        ..VehicleProfile::COMANCHE
    }
}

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

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 360,
    left_display: DesignRect::new(185, 300, 124, 100),
    right_display: DesignRect::new(331, 300, 124, 100),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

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

/// Small standby dial of the reference under-screen row: light ivory face,
/// thin dark bezel, sparse ticks and a single dark needle. Distinct from the
/// black-face flight gauges - these read as the cream-backed auxiliary
/// instruments they are rather than dark pinwheels.
fn standby_gauge(elements: &mut Vec<CockpitElement>, cx: i32, cy: i32, radius: i32, needle_angle: f32) {
    use Paint::*;
    elements.push(circle(cx, cy, radius, Black));
    elements.push(ring(cx, cy, radius, Rubber));
    elements.push(ring(cx, cy, radius - 1, Edge));
    for tick in 0..8 {
        let angle = tick as f32 * std::f32::consts::TAU / 8.0;
        let inner = radius - 4;
        let x0 = cx + (inner as f32 * angle.cos()) as i32;
        let y0 = cy + (inner as f32 * angle.sin()) as i32;
        let x1 = cx + ((radius - 2) as f32 * angle.cos()) as i32;
        let y1 = cy + ((radius - 2) as f32 * angle.sin()) as i32;
        elements.push(line(x0, y0, x1, y1, White));
    }
    let nx = cx + ((radius - 4) as f32 * needle_angle.cos()) as i32;
    let ny = cy + ((radius - 4) as f32 * needle_angle.sin()) as i32;
    elements.push(line(cx, cy, nx, ny, White));
    elements.push(circle(cx, cy, 2, PanelLight));
}

fn push_gauge_row(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(180, 420, 460, 456, PanelDark),
        outline(180, 420, 460, 456, Rubber),
    ]);
    // Five dark-faced standby dials and the blanked second instrument bay.
    for index in 0..6 {
        let x = 210 + index * 44;
        if index == 1 {
            elements.push(circle(x, 438, 14, Panel));
            elements.push(ring(x, 438, 14, Rubber));
            elements.push(rect(x - 7, 437, x + 7, 439, PanelLight));
        } else {
            standby_gauge(elements, x, 438, 14, -0.8 + index as f32 * 0.55);
        }
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The reference floor console is an open dark tunnel with the control
    // stick rising out of it - no busy switch matrix under the displays.
    elements.extend([
        poly(&[(262, 456), (378, 456), (392, 540), (248, 540)], Black),
        line(262, 456, 248, 520, Rubber),
        line(378, 456, 392, 520, Rubber),
        // Stick boot and column, kept low so the grip clears the gauge row.
        circle(320, 500, 16, Rubber),
        ring(320, 500, 16, Black),
        ring(320, 500, 10, Black),
        thick_line(320, 506, 319, 474, 9, Rubber),
        poly(
            &[(312, 478), (328, 474), (330, 460), (323, 455), (314, 458), (309, 468)],
            Black,
        ),
        circle(319, 466, 3, PanelDark),
    ]);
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

pub fn cockpit_plan() -> CockpitPlan {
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
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: ROOIVALK_THEME,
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
