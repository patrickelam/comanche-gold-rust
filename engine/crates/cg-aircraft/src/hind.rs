//! Mi-24 Hind.
//!
//! Flight/armament: the flying tank. Fastest Soviet type, toughest airframe
//! on the roster, but heavy and ungainly. The twin side gun fit uses the
//! Hip's heavy cannon profile - 10-payload rounds and the deep report - with
//! the upper barrel slaved to the lower mount's solution and alternating
//! fire. Rocket
//! volume is the historical Soviet loadout; ATGMs cap at the 8x AT-6 fit.
//! Thirty-two
//! stations of rocket volume reach the 128-round cap exactly. No Hellfires:
//! the class is capped at zero and removed from weapon selection.
//!
//! Cockpit composition from reference photography of the pilot's rear
//! cockpit: dense Soviet analog instrumentation on turquoise enamel, a
//! small weapons display at the top center of the panel, a large
//! multi-function screen dominating the right half, heavy rounded oval
//! canopy framing, and the central stick rising in front of the gauge
//! cluster. The live display apertures follow the reference layout: the
//! small center screen and the big right screen.

use crate::cockpit::{
    circle, gauge, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, stealth_floor_feet, AircraftSpec, CockpitSpec};
use cg_core::sim::weapon_toggle;
use cg_core::vehicle::{CannonMountAim, CannonMountProfile};
use cg_core::VehicleProfile;

pub const ID: &str = "hind";
pub const DISPLAY_NAME: &str = "Mi-24 Hind";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "HIND.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        base_hardpoints: 32,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(39),
        disabled_weapons: weapon_toggle::HELLFIRES,
        // The right-side gun is more limited turning back across the nose
        // (left, positive oracle azimuth) than outward to the right.
        gun_azimuth_min: -deg(15.0),
        gun_azimuth_max: deg(10.0),
        gun_elevation_min: -deg(50.0),
        gun_elevation_max: deg(20.0),
        cannon_sound: "TANKBOOM.WAV",
        // hibh_bod.3do: attachment 7 sits far forward off-center right;
        // pylon pair 5/6, outers estimated.
        gun_mount_attachment: [183379, -1533043, -703080],
        ordnance_attachments: [
            [-404619, 75620, -631235],
            [404476, 75620, -631235],
            [-647390, 75620, -631235],
            [647162, 75620, -631235],
        ],
        // hibh_bod header lower extent: 14.0 ft - the tall Hind gear.
        gear_underside: gear_underside_for_depth(1221729),
        gravity_bias: -2328,
        lift_scale: scale(1.35),
        cyclic_gain: 78643,
        attitude_spring_rate: 6,
        pedal_gain: 2867,
        flapback_onset: 245252,
        flapback_strong_onset: 264541,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.65),
        turbulence_scale: scale(0.7),
        ceiling_altitude: 97580483,
        detection_scale: scale(1.08),
        // The flying barn cannot hide completely: even fully masked at zero
        // altitude the Hind stays detectable inside 360 ft.
        stealth_floor: stealth_floor_feet(360.0),
        sensor_range_scale: scale(0.8),
        cannon_payload: 10,
        cannon_rof_scale: scale(0.6),
        // Twin side-mounted cannon: the upper barrel copies the lower gun's
        // servo exactly, so its slightly higher impact comes from physical
        // muzzle displacement rather than a separate fire-control solution.
        // The half-period cadence offset alternates the two barrels.
        secondary_cannon_mount: Some(CannonMountProfile {
            attachment: [183379, -1533043, -603080],
            trainable: true,
            azimuth_min: -deg(15.0),
            azimuth_max: deg(10.0),
            elevation_min: -deg(50.0),
            elevation_max: deg(20.0),
            fixed_tilt: 0,
            fixed_arc: 0,
            payload: 10,
            rof_scale: scale(0.6),
            rounds_per_shot: 2,
            cadence_phase_offset: 128,
            aim: CannonMountAim::SlaveToPrimary,
        }),
        store_caps: caps(1200, 128, 0),
        cannon_fire_control_refresh_period: 4,
        ..VehicleProfile::COMANCHE
    }
}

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

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 320,
    left_display: DesignRect::new(272, 302, 100, 80),
    right_display: DesignRect::new(426, 296, 140, 106),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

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

/// Trace a rounded-rectangle path as a closed point chain: straight edges
/// joined by quarter-arc corners sampled coarsely enough to read as the
/// cast rubber rim of the Hind's armored center glass.
fn arc_points(
    points: &mut Vec<(i32, i32)>,
    cx: i32,
    cy: i32,
    radius: i32,
    start_deg: f32,
) {
    for step in 0..=3 {
        let angle = (start_deg + step as f32 * 30.0).to_radians();
        points.push((
            cx + (radius as f32 * angle.cos()) as i32,
            cy + (radius as f32 * angle.sin()) as i32,
        ));
    }
}

fn rounded_rect_points(x0: i32, y0: i32, x1: i32, y1: i32, radius: i32) -> Vec<(i32, i32)> {
    let mut points = Vec::with_capacity(24);
    points.push((x0 + radius, y0));
    points.push((x1 - radius, y0));
    arc_points(&mut points, x1 - radius, y0 + radius, radius, -90.0);
    points.push((x1, y1 - radius));
    arc_points(&mut points, x1 - radius, y1 - radius, radius, 0.0);
    points.push((x0 + radius, y1));
    arc_points(&mut points, x0 + radius, y1 - radius, radius, 90.0);
    points.push((x0, y0 + radius));
    arc_points(&mut points, x0 + radius, y0 + radius, radius, 180.0);
    points
}

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The reference windscreen (hind_2): the forward view is dominated by
    // one big round window whose rim is a ring of chunky trapezoidal frame
    // segments bolted together. The band curves up over the top and back
    // down the sides in a continuous horseshoe; the ring's lower arc dives
    // behind the panel. Everything inside and outside the ring is glass.
    let cx = 320.0f32;
    let cy = 196.0f32;
    let rx_outer = 216.0f32;
    let ry_outer = 192.0f32;
    let rx_inner = 184.0f32;
    let ry_inner = 162.0f32;
    let segments = 14usize;
    // Segments overlap slightly at the joints: the bolted ring is one
    // continuous band — the seams are thin dark seams, not open glass.
    let gap = -0.012f32;
    for index in 0..segments {
        let a0 = index as f32 / segments as f32 * std::f32::consts::TAU + gap;
        let a1 = (index + 1) as f32 / segments as f32 * std::f32::consts::TAU - gap;
        let outer = |a: f32| (cx + rx_outer * a.cos(), cy - ry_outer * a.sin());
        let inner = |a: f32| (cx + rx_inner * a.cos(), cy - ry_inner * a.sin());
        let (o0, o1, i0, i1) = (outer(a0), outer(a1), inner(a0), inner(a1));
        elements.push(CockpitElement::FillPolygon {
            points: vec![
                (o0.0 as i32, o0.1 as i32),
                (o1.0 as i32, o1.1 as i32),
                (i1.0 as i32, i1.1 as i32),
                (i0.0 as i32, i0.1 as i32),
            ],
            paint: Rubber,
        });
        // Thin radial seam at each joint, plus fastener dots along the
        // inner rim.
        let seam = index as f32 / segments as f32 * std::f32::consts::TAU;
        let (so, si) = (outer(seam), inner(seam));
        elements.push(line(so.0 as i32, so.1 as i32, si.0 as i32, si.1 as i32, Edge));
        let joint = inner(seam + 0.02);
        elements.push(circle(joint.0 as i32, joint.1 as i32, 2, Edge));
    }
    // Corner cast members sweeping down the sides.
    curved_member(elements, &[(0, 320), (8, 220), (14, 132)], 10, Rubber);
    curved_member(elements, &[(640, 320), (632, 220), (626, 132)], 10, Rubber);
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
    let d = COCKPIT_LAYOUT.left_display;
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

pub fn cockpit_plan() -> CockpitPlan {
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
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: HIND_THEME,
        elements,
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    sort_order: None,
    preview_zoom: 130,
    preview_raise: 0,
    profile,
    cockpit: Some(CockpitSpec {
        layout: COCKPIT_LAYOUT,
        build_plan: cockpit_plan,
    }),
};
