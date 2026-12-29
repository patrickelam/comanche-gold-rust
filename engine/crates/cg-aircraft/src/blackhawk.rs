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
use crate::{caps, deg, gear_underside_for_depth, max_hellfires_then_rockets, scale, AircraftSpec, CockpitSpec};
use cg_core::vehicle::{CannonBatteryMode, CannonMountAim, CannonMountProfile};
use cg_core::VehicleProfile;

pub const ID: &str = "blackhawk";
pub const DISPLAY_NAME: &str = "MH-60L Black Hawk";

pub fn profile() -> VehicleProfile {
    let store_caps = caps(3000, 76, 16);
    VehicleProfile {
        model_asset: "MH60BLCK.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Side-by-side cockpit, pilot in command in the RIGHT seat.
        seat_lateral_offset: 290000,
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
        // Door-gunner coverage: priority/memory acquisition reaches the
        // sides and rear quarters, excluding only a ±45-degree blind sector
        // dead aft.
        target_scan_rear_blind_half_angle: Some(deg(45.0)),
        store_caps,
        default_ordnance_loadout: max_hellfires_then_rockets(16, store_caps),
        cannon_fire_control_refresh_period: 1,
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
    left_display: DesignRect::new(215, 310, 112, 96),
    right_display: DesignRect::new(366, 310, 112, 96),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: true,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Paired raked windshield posts land behind the glareshield.
    elements.extend([
        thick_line(0, 120, 44, 34, 6, Rubber),
        thick_line(44, 34, 110, 0, 5, Rubber),
        thick_line(596, 34, 530, 0, 5, Rubber),
        thick_line(224, 0, 250, 299, 13, Rubber),
        thick_line(416, 0, 390, 299, 13, Rubber),
        thick_line(230, 34, 253, 289, 3, Panel),
        thick_line(410, 34, 387, 289, 3, Panel),
        rect(24, 22, 64, 40, PanelDark),
        outline(24, 22, 64, 40, Rubber),
        rect(576, 22, 616, 40, PanelDark),
        outline(576, 22, 616, 40, Rubber),
    ]);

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
        poly(&[(18, 328), (56, 298), (584, 298), (622, 328), (622, 362),
            (18, 362)], PanelDark),
        poly(
            &[
                (56, 288),
                (584, 288),
                (612, 298),
                (628, 318),
                (622, 344),
                (606, 352),
                (592, 330),
                (572, 314),
                (68, 314),
                (48, 330),
                (34, 352),
                (18, 344),
                (12, 318),
                (28, 298),
            ],
            Rubber,
        ),
        poly(
            &[(68, 294), (572, 294), (598, 304), (612, 320), (606, 336), (596, 332), (580, 312), (60, 312), (44, 332), (34, 336), (28, 320), (42, 304)],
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
    // center pair are the layout contract; the outers are painted as dark
    // glass with bezel buttons and dim symbology so all four read as MFDs.
    for base_x in [84, 515] {
        elements.push(CockpitElement::DisplayBezel {
            display: DesignRect::new(base_x, 320, 92, 76),
        });
        // Dim painted page content: horizontal symbology bars and a faint
        // boxed region, like an MFD sitting on a sensor page.
        for row in 0..4 {
            let y = 330 + row * 14;
            elements.extend([
                rect(base_x + 12, y, base_x + 62 - row * 6, y + 4, GreenDim),
                rect(base_x + 12, y + 7, base_x + 40 + row * 4, y + 9, PanelLight),
            ]);
        }
        elements.extend([
            outline(base_x + 56, 350, base_x + 82, 382, GreenDim),
            rect(base_x + 60, 354, base_x + 78, 378, PanelDark),
        ]);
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
    // Twin keypad blocks flanking a narrow center switch column, per the
    // UH-60M console: dense backlit button grids rather than radio strips.
    for base_x in [238, 314] {
        elements.extend([
            rect(base_x, 410, base_x + 66, 536, PanelDark),
            outline(base_x, 410, base_x + 66, 536, Edge),
        ]);
        for row in 0..7 {
            for column in 0..4 {
                let x = base_x + 7 + column * 14;
                let y = 417 + row * 16;
                elements.extend([
                    rect(x, y, x + 10, y + 11, Panel),
                    outline(x, y, x + 10, y + 11, if (row + column) % 3 == 0 { GreenDim } else { PanelLight }),
                ]);
            }
        }
    }
    for row in 0..6 {
        let y = 416 + row * 19;
        elements.push(circle(309, y + 5, 4, if row % 2 == 0 { Amber } else { PanelLight }));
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
        ]);
    }
}

fn push_side_wrap(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The door rail turns away from the windscreen at the heavy sloping
    // post. A broad sill ties its foot into the chin window and sidewall.
    let shelf = [(618, 345), (665, 361), (699, 370), (730, 372), (785, 384)];
    elements.extend([
        // Overlap the diagonal canopy rail so rasterization cannot leave a sky seam.
        poly(&[(514, -8), (785, -8), (785, 38), (688, 53), (596, 36), (530, 2)], PanelDark),
        thick_line(596, 34, 688, 53, 15, Rubber),
        thick_line(688, 53, 785, 38, 13, Rubber),
        poly(&[(674, 50), (689, 48), (706, 156), (723, 253), (738, 374),
            (717, 377), (706, 257), (690, 158)], Rubber),
        thick_line(685, 61, 702, 156, 4, Panel),
        thick_line(702, 156, 731, 366, 4, Panel),
        poly(&[shelf[0], shelf[1], shelf[2], shelf[3], shelf[4], (785, 540),
            (693, 540), (703, 422), (674, 394), (630, 364)], PanelDark),
        poly(&[(715, 391), (785, 404), (785, 540), (707, 540)], Panel),
        thick_line(730, 372, 713, 450, 8, Rubber),
        thick_line(713, 450, 709, 540, 8, Rubber),
    ]);
    for pair in shelf.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(thick_line(x0, y0, x1, y1, 9, Rubber));
    }
    for row in 0..3 {
        for column in 0..3 {
            let x = 719 + column * 19;
            let y = 423 + row * 18;
            elements.extend([
                rect(x, y, x + 14, y + 9, Black),
                outline(x, y, x + 14, y + 9, PanelLight),
            ]);
        }
    }
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(224);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_glareshield(&mut elements);
    // The corner-window erase must precede the display and pedestal layers
    // so anything overlapping the opening edge paints back over it.
    push_corner_windows(&mut elements);
    push_outer_displays(&mut elements);
    push_center_pedestal(&mut elements);
    push_side_wrap(&mut elements);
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
    preview_zoom: 140,
    preview_raise: 20,
    profile,
    cockpit: Some(CockpitSpec {
        layout: COCKPIT_LAYOUT,
        build_plan: cockpit_plan,
    }),
};
