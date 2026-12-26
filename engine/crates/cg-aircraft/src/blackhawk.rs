//! MH-60L Black Hawk.
//!
//! Flight/stores: power-rich utility airframe in DAP gunship trim; an
//! Apache-class external load but a big, draggy target. Both doors carry an
//! M134-class minigun in mirrored non-overlapping windows (-130..-20 right,
//! +20..+130 left). Only the mount on the locked target's side fires, forcing
//! tangential flight without doubling the gun volume. High cyclic rate: one
//! round per tracer, four times the stock acceptance cadence, damage a single
//! point per hit, deep shared belt.
//!
//! Cockpit composition from glass-cockpit reference photography: a wide
//! continuous glareshield with drooping curved ends, a four-across display
//! panel row (the center pair carry the two live MFDs), and a tall center
//! pedestal stacked with radios. The pilot in command flies from the RIGHT
//! seat, so the pedestal leans left of screen center and the right half of
//! the panel carries the primary instruments.

use crate::cockpit::{
    circle, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout, CockpitPlan,
    CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, AircraftSpec, CockpitSpec};
use cg_core::vehicle::{CannonBatteryMode, CannonMountAim, CannonMountProfile};
use cg_core::VehicleProfile;

pub const ID: &str = "blackhawk";
pub const DISPLAY_NAME: &str = "MH-60L Black Hawk";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "MH60BLCK.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Side-by-side cockpit, pilot in command in the RIGHT seat.
        seat_lateral_offset: 150000,
        base_hardpoints: 16,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(20),
        // mhdh_bod.3do: attachment 7 sits off-center right - the door
        // position on the pilot's side. ESSS stub pair 5/6, outers estimated.
        gun_mount_attachment: [183379, -1037863, -527703],
        ordnance_attachments: [
            [-414935, -254498, -455858],
            [394161, -254498, -455858],
            [-663896, -254498, -455858],
            [630658, -254498, -455858],
        ],
        // mhdh_bod header lower extent: 10.9 ft.
        gear_underside: gear_underside_for_depth(954150),
        // Negative azimuth is right of the nose in oracle units.
        gun_azimuth_min: -deg(130.0),
        gun_azimuth_max: -deg(20.0),
        gun_elevation_min: -deg(60.0),
        gun_elevation_max: deg(30.0),
        cannon_payload: 1,
        cannon_rof_scale: scale(4.0),
        cannon_rounds_per_shot: 1,
        // Mirrored left door gun. The side-exclusive battery selects only the
        // mount on the locked target's side, so the non-overlapping windows
        // never fire across the nose or simultaneously.
        secondary_cannon_mount: Some(CannonMountProfile {
            attachment: [-183379, -1037863, -527703],
            trainable: true,
            azimuth_min: deg(20.0),
            azimuth_max: deg(130.0),
            elevation_min: -deg(60.0),
            elevation_max: deg(30.0),
            fixed_tilt: 0,
            fixed_arc: 0,
            payload: 1,
            rof_scale: scale(4.0),
            rounds_per_shot: 1,
            cadence_phase_offset: 0,
            aim: CannonMountAim::Independent,
        }),
        cannon_battery_mode: CannonBatteryMode::SideExclusive,
        default_cannon_rounds: Some(3000),
        gravity_bias: -2018,
        lift_scale: scale(1.45),
        cyclic_gain: 88474,
        attitude_spring_rate: 6,
        pedal_gain: 3405,
        flapback_onset: 216399,
        flapback_strong_onset: 233418,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.9),
        turbulence_scale: scale(0.9),
        ceiling_altitude: 113351066,
        detection_scale: scale(1.08),
        sensor_range_scale: scale(0.95),
        store_caps: caps(3000, 76, 16),
        ..VehicleProfile::COMANCHE
    }
}

const BLACKHAWK_THEME: CockpitTheme = CockpitTheme {
    black: [5, 6, 7],
    panel_dark: [21, 24, 27],
    panel: [43, 47, 51],
    panel_light: [90, 94, 98],
    edge: [146, 148, 144],
    rubber: [9, 10, 12],
    green: [82, 255, 92],
    green_dim: [18, 126, 43],
    amber: [255, 191, 38],
    red: [222, 50, 34],
    white: [221, 219, 203],
};

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 350,
    left_display: DesignRect::new(228, 304, 118, 96),
    right_display: DesignRect::new(356, 304, 118, 96),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: true,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Wide open windshield: slim corner posts and a faint center divider.
    // The Blackhawk windshield wiper boxes sit at the top corners.
    elements.extend([
        thick_line(0, 120, 44, 34, 6, Rubber),
        thick_line(44, 34, 110, 0, 5, Rubber),
        thick_line(640, 120, 596, 34, 6, Rubber),
        thick_line(596, 34, 530, 0, 5, Rubber),
        thick_line(318, 0, 314, 296, 4, Rubber),
        rect(24, 22, 64, 40, PanelDark),
        outline(24, 22, 64, 40, Rubber),
        rect(576, 22, 616, 40, PanelDark),
        outline(576, 22, 616, 40, Rubber),
    ]);
    for (x, y) in [(36, 60), (70, 22), (604, 60), (570, 22), (317, 60)] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 352),
        (25, 350),
        (55, 342),
        (90, 330),
        (130, 318),
        (170, 310),
        (210, 306),
        (430, 306),
        (470, 310),
        (510, 318),
        (550, 330),
        (585, 342),
        (615, 350),
        (640, 352),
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
    let inset: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 16 } else { y }))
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
        .map(|&(x, y)| (x, if y < 500 { y + 34 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel,
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: inset,
            spacing: 9,
            seed: 0xb1ac_ea0c,
            dark: PanelDark,
            light: Panel,
        },
    ]);
}

fn push_glareshield(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The big continuous hood with heavy drooping ends, the most
    // recognizable shape of the UH-60M panel.
    elements.extend([
        poly(
            &[
                (64, 296),
                (576, 296),
                (606, 306),
                (618, 322),
                (606, 334),
                (586, 316),
                (566, 308),
                (74, 308),
                (54, 316),
                (34, 334),
                (22, 322),
                (34, 306),
            ],
            Rubber,
        ),
        poly(
            &[(74, 300), (566, 300), (592, 308), (600, 318), (590, 322), (570, 310), (70, 310), (50, 322), (40, 318), (48, 308)],
            PanelDark,
        ),
    ]);
    for x in (100..=540).step_by(40) {
        elements.push(circle(x, 303, 1, Edge));
    }
}

fn push_outer_displays(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Decorative outer display pair of the four-across glass row. The live
    // center pair are the layout contract; these are painted facsimiles.
    for base_x in [86, 486] {
        elements.extend([
            rect(base_x, 316, base_x + 92, 396, Black),
            outline(base_x, 316, base_x + 92, 396, PanelLight),
            outline(base_x - 6, 310, base_x + 98, 402, Edge),
        ]);
        for row in 0..3 {
            for column in 0..3 {
                let x = base_x + 10 + column * 26;
                let y = 328 + row * 22;
                elements.push(circle(x + 8, y + 8, 9, PanelDark));
                elements.push(CockpitElement::Ring {
                    cx: x + 8,
                    cy: y + 8,
                    radius: 9,
                    paint: GreenDim,
                });
            }
        }
    }
}

fn push_center_pedestal(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Tall radio pedestal between the seats, biased left of screen center
    // because the pilot-in-command right seat is the eye point.
    elements.extend([
        poly(&[(240, 404), (366, 404), (380, 540), (226, 540)], PanelDark),
        line(240, 404, 226, 520, Edge),
        line(366, 404, 380, 520, Edge),
    ]);
    for row in 0..5 {
        let y = 412 + row * 24;
        elements.extend([
            rect(252, y, 352, y + 16, Black),
            outline(252, y, 352, y + 16, PanelLight),
        ]);
        for column in 0..6 {
            elements.push(circle(262 + column * 16, y + 8, 3, if row % 2 == 0 { GreenDim } else { PanelLight }));
        }
    }
}

fn push_corner_windows(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // UH-60 chin windows: the windshield wraps down past the lower panel
    // corners, opening the footwell edges to the outside. The erase punches
    // through the panel shell and everything painted into the corners; the
    // frame lines then draw the structural window boundary back over the
    // opening edge.
    for mirror in [false, true] {
        let flip = |x: i32| if mirror { 640 - x } else { x };
        elements.push(CockpitElement::ErasePolygon {
            points: vec![
                (flip(0), 358),
                (flip(34), 352),
                (flip(88), 392),
                (flip(134), 470),
                (flip(148), 540),
                (flip(0), 540),
            ],
        });
        // Structural members around the opening: the diagonal corner post
        // separating windshield side glass from the chin window, then the
        // heavy sill running down the inner boundary.
        elements.extend([
            thick_line(flip(0), 358, flip(34), 352, 4, Rubber),
            thick_line(flip(34), 352, flip(88), 392, 6, Rubber),
            thick_line(flip(88), 392, flip(134), 470, 6, Rubber),
            thick_line(flip(134), 470, flip(148), 540, 6, Rubber),
            line(flip(40), 356, flip(92), 395, Edge),
            line(flip(94), 396, flip(137), 468, Edge),
        ]);
        for (x, y) in [(60, 372), (110, 430), (130, 500)] {
            elements.push(circle(flip(x), y, 2, Edge));
        }
    }
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(192);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_glareshield(&mut elements);
    // The corner-window erase must precede the display and pedestal layers
    // so anything overlapping the opening edge paints back over it.
    push_corner_windows(&mut elements);
    push_outer_displays(&mut elements);
    push_center_pedestal(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: BLACKHAWK_THEME,
        elements,
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    sort_order: None,
    preview_zoom: 130,
    preview_raise: 12,
    profile,
    cockpit: Some(CockpitSpec {
        layout: COCKPIT_LAYOUT,
        build_plan: cockpit_plan,
    }),
};
