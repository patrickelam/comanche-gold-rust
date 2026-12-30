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
use cg_core::vehicle::{CannonMountAim, CannonMountProfile};
use cg_core::VehicleProfile;

pub const ID: &str = "gazelle";
pub const DISPLAY_NAME: &str = "SA-342 Gazelle";

pub fn profile() -> VehicleProfile {
    let store_caps = caps(2400, 24, 4);
    VehicleProfile {
        model_asset: "GAZELLE.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Side-by-side cabin, pilot in the RIGHT seat (type-certificated RH
        // seat at STA +1440mm). Attachment units, roughly 350k per meter.
        seat_lateral_offset: 210000,
        // Light scout: two stores stations, four slots.
        base_hardpoints: 4,
        efams_hardpoints: 0,
        hardpoint_count: 2,
        hull_override: Some(16),
        // gzbh_bod.3do's authored right-fuselage gun point is only +232k,
        // almost directly below the right-seat camera. The twin-gun gameplay
        // fit instead uses a pylon-line position one foot outside the stores
        // stations' lateral reach (attachments 5/6) so the fire visibly
        // originates outside the side-by-side cockpit; vertical/longitudinal
        // position still comes from the gun.
        trainable_cannon: true,
        gun_azimuth_min: -deg(3.0),
        gun_azimuth_max: deg(3.0),
        gun_elevation_min: -deg(3.0),
        gun_elevation_max: deg(3.0),
        cannon_fixed_arc: deg(4.0),
        gun_mount_attachment: [377864, -116616, -270936],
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
        cannon_sound: "GUN.WAV",
        cannon_rof_scale: scale(4.0),
        cannon_fire_control_refresh_period: 1,
        cannon_rounds_per_shot: 1,
        // Left wing-root gun. It trains independently from the same target,
        // so close-range parallax produces distinct left/right reticles.
        secondary_cannon_mount: Some(CannonMountProfile {
            attachment: [-366659, -116616, -270936],
            trainable: true,
            azimuth_min: -deg(3.0),
            azimuth_max: deg(3.0),
            elevation_min: -deg(3.0),
            elevation_max: deg(3.0),
            fixed_tilt: 0,
            fixed_arc: deg(4.0),
            payload: 1,
            rof_scale: scale(4.0),
            rounds_per_shot: 1,
            cadence_phase_offset: 128,
            aim: CannonMountAim::Independent,
        }),
        default_cannon_rounds: Some(2400),
        // HOT-class wire/SACLOS anti-tank missiles map onto the manual
        // beam-riding behavior: continuous aim, no target-object memory.
        beam_riding_atgm: true,
        store_caps,
        // ATGMs are available up to the full four-station fit, but the
        // light-attack default stays the rocket pod loadout.
        default_ordnance_loadout: Some(cg_core::OrdnanceLoadout {
            rockets: 16,
            stingers: 0,
            hellfires: 0,
        }),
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
    left_display: DesignRect::new(193, 345, 106, 102),
    right_display: DesignRect::new(336, 345, 106, 102),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: true,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Thin arcing bubble-canopy frames. The right frame sits closer and
    // wider because the pilot flies from the right seat.
    elements.extend([
        thick_line(4, 118, 60, 20, 5, Rubber),
        thick_line(60, 20, 152, 0, 5, Rubber),
        thick_line(8, 400, 30, 210, 4, Rubber),
        thick_line(30, 210, 4, 118, 4, Rubber),
        // The side posts continue down the frame edges into the sill line
        // of the footwell openings instead of ending in open glass.
        thick_line(8, 400, 2, 452, 4, Rubber),
    ]);
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Low narrow shelf biased left of center: the shared center pedestal is
    // to the pilot's left in the right seat.
    let contour = [
        (0, 464),
        (40, 458),
        (90, 448),
        (140, 436),
        (180, 426),
        (220, 420),
        (420, 420),
        (470, 426),
        (520, 438),
        (570, 452),
        (610, 460),
        (640, 464),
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
    // The shelf edge seam only reads as structure where the shelf survives:
    // the flanks are erased to footwell glass, so seam segments outside the
    // pedestal span would float as unconnected wires across open canopy.
    for pair in contour[..12].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        let mid_x = (x0 + x1) / 2;
        if (180..=460).contains(&mid_x) {
            elements.push(line(x0, y0, x1, y1, Rubber));
        }
    }
}

fn push_pedestal(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Center pedestal glareshield hood over the twin display openings.
    elements.extend([
        poly(
            &[
                (176, 332),
                (458, 332),
                (478, 344),
                (470, 356),
                (448, 346),
                (186, 346),
                (164, 356),
                (156, 344),
            ],
            Rubber,
        ),
        poly(
            &[(186, 337), (448, 337), (462, 345), (454, 349), (442, 344), (198, 344), (186, 349), (178, 345)],
            PanelDark,
        ),
        // Pedestal body below the displays: analog gauges and radio stack.
        poly(&[(200, 446), (434, 446), (448, 540), (186, 540)], PanelDark),
        line(200, 446, 186, 520, Edge),
        line(434, 446, 448, 520, Edge),
    ]);
    for index in 0..4 {
        elements.push(gauge(228 + index * 60, 472, 15, 0.8 + index as f32 * 1.1));
    }
    for row in 0..3 {
        for column in 0..4 {
            let x = 232 + column * 42;
            let y = 500 + row * 13;
            elements.extend([
                rect(x, y, x + 30, y + 9, Black),
                outline(x, y, x + 30, y + 9, PanelLight),
            ]);
        }
    }
    // Small moving-map box on top of the pedestal, left of the displays.
    elements.extend([
        rect(150, 340, 190, 400, PanelDark),
        outline(150, 340, 190, 400, Edge),
        rect(155, 346, 185, 380, Black),
        outline(155, 346, 185, 380, GreenDim),
    ]);
}

fn push_corner_openings(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The bubble canopy continues into the footwells: everything outside
    // the narrow center pedestal is glass down to the floor. Erase both
    // lower corners through the shelf and console fills, then draw the slim
    // sill members back along the opening edges.
    for mirror in [false, true] {
        let flip = |x: i32| if mirror { 640 - x } else { x };
        // The opening runs from the outer frame edge all the way in to the
        // pedestal stem: the triangular shelf surface flanking the stem is
        // glass too, leaving the stem as the only opaque structure below.
        elements.push(CockpitElement::ErasePolygon {
            points: vec![
                (flip(0), 452),
                (flip(56), 446),
                (flip(128), 443),
                (flip(198), 444),
                (flip(182), 540),
                (flip(0), 540),
            ],
        });
        elements.extend([
            thick_line(flip(0), 452, flip(56), 446, 4, Rubber),
            thick_line(flip(56), 446, flip(128), 443, 5, Rubber),
            thick_line(flip(128), 443, flip(198), 444, 5, Rubber),
        ]);
    }
}

fn push_right_door(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // One curved jamb and a low sill leave the side glass undivided.
    let jamb = [(470, -4), (560, 12), (621, 64), (648, 143),
        (649, 259), (638, 452)];
    for pair in jamb.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(thick_line(x0, y0, x1, y1, 10, Rubber));
        elements.push(thick_line(x0 + 2, y0, x1 + 2, y1, 3, Panel));
    }
    elements.extend([
        poly(&[(638, 452), (742, 411), (742, 540), (692, 540), (666, 485)], PanelDark),
        thick_line(638, 452, 742, 411, 8, Rubber),
    ]);
}

fn push_side_details(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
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
    // The corner erase follows the shell so the shelf fill opens up; the
    // pedestal and stick then paint back over the center.
    push_corner_openings(&mut elements);
    push_right_door(&mut elements);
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
    preview_zoom: 110,
    preview_raise: 8,
    profile,
    cockpit: Some(CockpitSpec {
        layout: COCKPIT_LAYOUT,
        build_plan: cockpit_plan,
    }),
};
