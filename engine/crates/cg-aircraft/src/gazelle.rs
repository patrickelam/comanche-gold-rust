//! SA-342 Gazelle.
//!
//! Flight/armament: the light scout mosquito - a quarter of the Comanche's
//! weight class, single engine, fragile, but tiny and nimble. Small stores
//! fit: a handful of HOT-class ATGMs or light rockets. Twin M621-class 20mm
//! cannon sit at the wing roots and train independently on the locked target,
//! alternating fire at the M134-class profile: one damage per hit, one round
//! per tracer, high cyclic rate, and a deep shared 2,000-round belt.
//!
//! Cockpit composition from reference photography. The Gazelle is a small
//! bubble-canopy helicopter: nearly uninterrupted curved glass all around,
//! thin arcing canopy frames, and a narrow central instrument pedestal
//! shared between the two front seats. The pilot flies from the RIGHT seat,
//! so the composition is biased: the pedestal sits left of screen center
//! and the right-forward quarter stays open glass.

use crate::cockpit::{
    circle, gauge, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, AircraftSpec, CockpitSpec};
use cg_core::sim::weapon_toggle;
use cg_core::vehicle::{CannonMountAim, CannonMountProfile};
use cg_core::VehicleProfile;

pub const ID: &str = "gazelle";
pub const DISPLAY_NAME: &str = "SA-342 Gazelle";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "GAZELLE.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Side-by-side cabin, pilot in the RIGHT seat (type-certificated RH
        // seat at STA +1440mm). Attachment units, roughly 350k per meter.
        seat_lateral_offset: 100000,
        // Light scout: two stores stations, four slots.
        base_hardpoints: 4,
        efams_hardpoints: 0,
        hardpoint_count: 2,
        hull_override: Some(12),
        // gzbh_bod.3do: attachment 3/4 at +232k right side matches the M621
        // 20mm cannon's real right-fuselage mount. The multi-gun fit mirrors
        // that point on the left wing root and gives each gun its own limited
        // training solution. The stores pair is attachments 5/6.
        trainable_cannon: true,
        gun_azimuth_min: -deg(30.0),
        gun_azimuth_max: deg(30.0),
        gun_elevation_min: -deg(35.0),
        gun_elevation_max: deg(10.0),
        cannon_fixed_arc: deg(4.0),
        gun_mount_attachment: [232408, -116616, -270936],
        ordnance_attachments: [
            [-301123, -50421, -346112],
            [312328, -50421, -346112],
            // Two stations only: the trailing slots inherit the Comanche
            // baseline verbatim (inert - the two-station fire alternation
            // never indexes them).
            [260_653, -75_040, -498_022],
            [-261_295, -75_040, -498_022],
        ],
        // gzbh_bod header lower extent: 9.9 ft - shallowest of the roster.
        gear_underside: gear_underside_for_depth(864832),
        // Heavier vertical pull than the Comanche makes the light scout
        // drop decisively; the stronger rotor keeps that weight from
        // feeling sluggish and gives a tilted airframe much harder
        // horizontal acceleration for missile-dodging breaks.
        gravity_bias: -2520,
        lift_scale: scale(2.106),
        overtorque_stress_threshold: 126,
        overtorque_damage_threshold: 1079,
        cyclic_gain: 184025,
        attitude_spring_rate: 6,
        pedal_gain: 4740,
        flapback_onset: 331811,
        flapback_strong_onset: 357908,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        // The light scout is meant to sideslip freely: the stock
        // weathervane gain (-20) constantly pulls the nose back onto the
        // velocity vector, so a quarter-strength restoring force preserves
        // some stability without fighting sideways flight.
        weathervane_gain: -5,
        wind_scale: scale(1.3),
        turbulence_scale: scale(1.2),
        ceiling_altitude: 108422758,
        // Tiny airframe geometry plus the roster-wide low-altitude
        // signature reduction makes the Gazelle very hard to spot close to
        // the ground. Its fixed gear and external stores keep the
        // Comanche's stealth advantage clear.
        detection_scale: scale(0.88),
        sensor_range_scale: scale(0.75),
        cannon_payload: 1,
        cannon_rof_scale: scale(4.0),
        cannon_rounds_per_shot: 1,
        // Left wing-root gun. It trains independently from the same target,
        // so close-range parallax produces distinct left/right reticles.
        secondary_cannon_mount: Some(CannonMountProfile {
            attachment: [-232408, -116616, -270936],
            trainable: true,
            azimuth_min: -deg(30.0),
            azimuth_max: deg(30.0),
            elevation_min: -deg(35.0),
            elevation_max: deg(10.0),
            fixed_tilt: 0,
            fixed_arc: deg(4.0),
            payload: 1,
            rof_scale: scale(4.0),
            rounds_per_shot: 1,
            cadence_phase_offset: 128,
            aim: CannonMountAim::Independent,
        }),
        default_cannon_rounds: Some(2000),
        // No Hellfires for non-American airframes - rockets and Stingers only.
        disabled_weapons: weapon_toggle::HELLFIRES,
        store_caps: caps(2000, 24, 0),
        ..VehicleProfile::COMANCHE
    }
}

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

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 400,
    left_display: DesignRect::new(196, 308, 116, 88),
    right_display: DesignRect::new(322, 308, 116, 88),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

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

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(128);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_pedestal(&mut elements);
    push_side_details(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: GAZELLE_THEME,
        elements,
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    sort_order: None,
    preview_zoom: 100,
    preview_raise: 0,
    profile,
    cockpit: Some(CockpitSpec {
        layout: COCKPIT_LAYOUT,
        build_plan: cockpit_plan,
    }),
};
