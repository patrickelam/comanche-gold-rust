//! Mi-8MTV Hip.
//!
//! Flight/armament: the rocket truck. Slowest and heaviest of the roster,
//! underpowered at gross weight, but carries the volume fit of history -
//! six UB-32 pods were 192 S-5 rockets, and forty-eight stations reach the
//! 192-round cap exactly. No fire-and-forget ATGM class: the real Hip's
//! Sagger was hand-guided, so this airframe brawls with rockets and the
//! nose gun.
//!
//! The gunship-cannon fit: a deliberate quarter-rate cadence (a window
//! every 32 ticks - about two rounds a second) with a heavy 15-payload
//! round - the 105mm-howitzer fantasy rather than the literal A-10 round
//! (the oracle's type-7 template is stock payload 3 for every gun in the
//! game, so this deliberately departs from it). Each hit is devastating:
//! two rounds kill most vehicles outright. The report is TANKBOOM.WAV, the
//! deep 11025 Hz boom the M109 fires with. The flexible nose mount keeps a
//! few degrees of fine aim rather than training like a chin turret.
//!
//! Cockpit composition from reference photography: an angular faceted
//! greenhouse of flat glass panels with heavy frame members, a center
//! divider post, dense Soviet analog gauge clusters per pilot seat, and a
//! wide overhead switch panel. The commander flies from the LEFT seat, so
//! the primary gauge cluster sits dead ahead and the shared center
//! pedestal leans right of screen center. The theme carries the iconic
//! Soviet turquoise cockpit enamel.

use crate::cockpit::{
    circle, gauge, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, stealth_floor_feet, AircraftSpec, CockpitSpec};
use cg_core::sim::weapon_toggle;
use cg_core::VehicleProfile;

pub const ID: &str = "mi8";
pub const DISPLAY_NAME: &str = "Mi-8MTV Hip";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "MI8.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Side-by-side cockpit, commander in the LEFT seat - negative is left.
        seat_lateral_offset: -165000,
        base_hardpoints: 48,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(40),
        trainable_cannon: false,
        cannon_fixed_arc: deg(3.0),
        disabled_weapons: weapon_toggle::HELLFIRES,
        // hpbh_bod.3do: nose attachment 7, stores pylon pair 5/6, outers estimated.
        gun_mount_attachment: [-4696, -938817, -495961],
        ordnance_attachments: [
            [-427225, -66282, -517143],
            [422876, -66282, -517143],
            [-683560, -66282, -517143],
            [676602, -66282, -517143],
        ],
        // hpbh_bod header lower extent: 11.8 ft.
        gear_underside: gear_underside_for_depth(1033558),
        gravity_bias: -2483,
        lift_scale: scale(1.3),
        cyclic_gain: 68813,
        attitude_spring_rate: 7,
        pedal_gain: 2822,
        flapback_onset: 182736,
        flapback_strong_onset: 197109,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.6),
        turbulence_scale: scale(0.65),
        ceiling_altitude: 108422758,
        detection_scale: scale(1.28),
        // Same flying-barn floor as the Hind: the Hip never masks below 400 ft.
        stealth_floor: stealth_floor_feet(400.0),
        sensor_range_scale: scale(0.84),
        cannon_payload: 15,
        cannon_sound: "TANKBOOM.WAV",
        cannon_rof_scale: scale(0.25),
        store_caps: caps(1200, 192, 0),
        ..VehicleProfile::COMANCHE
    }
}

const HIP_THEME: CockpitTheme = CockpitTheme {
    black: [5, 8, 9],
    panel_dark: [16, 44, 44],
    panel: [30, 106, 106],
    panel_light: [72, 150, 146],
    edge: [150, 158, 152],
    rubber: [8, 10, 11],
    green: [96, 255, 110],
    green_dim: [20, 128, 52],
    amber: [255, 192, 40],
    red: [228, 54, 36],
    white: [226, 228, 214],
};

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 330,
    left_display: DesignRect::new(150, 306, 122, 98),
    right_display: DesignRect::new(286, 306, 122, 98),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Heavy faceted greenhouse frames: a strong center divider post, angled
    // side pillars, and a horizontal brow member where the flat panes meet.
    elements.extend([
        thick_line(318, 0, 320, 230, 8, Rubber),
        thick_line(0, 90, 90, 10, 9, Rubber),
        thick_line(90, 10, 150, 0, 8, Rubber),
        thick_line(640, 90, 550, 10, 9, Rubber),
        thick_line(550, 10, 490, 0, 8, Rubber),
        thick_line(110, 92, 318, 60, 5, Rubber),
        thick_line(322, 60, 530, 92, 5, Rubber),
        thick_line(0, 90, 40, 260, 9, Rubber),
        thick_line(640, 90, 600, 260, 9, Rubber),
    ]);
    for (x, y) in [
        (70, 44),
        (150, 76),
        (240, 70),
        (319, 110),
        (319, 170),
        (570, 44),
        (490, 76),
        (400, 70),
        (24, 170),
        (616, 170),
    ] {
        elements.push(circle(x, y, 2, Edge));
    }
    // Overhead switch panel across the brow.
    elements.extend([
        poly(&[(150, 0), (490, 0), (530, 26), (110, 26)], PanelDark),
        line(110, 26, 530, 26, Rubber),
    ]);
    for index in 0..12 {
        let x = 160 + index * 28;
        elements.push(rect(x, 8, x + 16, 18, if index % 3 == 0 { PanelLight } else { Black }));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 300),
        (30, 296),
        (70, 288),
        (110, 280),
        (150, 274),
        (200, 270),
        (440, 270),
        (490, 274),
        (530, 280),
        (570, 288),
        (610, 296),
        (640, 300),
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
        .map(|&(x, y)| (x, if y < 500 { y + 24 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel.clone(),
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: main_panel,
            spacing: 8,
            seed: 0x1118_0008,
            dark: PanelDark,
            light: PanelLight,
        },
    ]);
    for pair in contour[..12].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
}

fn push_pilot_clusters(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Copilot analog cluster to the right of the live displays; the left
    // seat's primary flight gauges live below the displays.
    elements.extend([
        rect(424, 300, 566, 404, PanelDark),
        outline(424, 300, 566, 404, Edge),
    ]);
    for row in 0..3 {
        for column in 0..4 {
            let x = 438 + column * 33;
            let y = 314 + row * 30;
            elements.push(gauge(x, y, 13, 0.5 + (row * 4 + column) as f32 * 0.7));
        }
    }
    // Lower flight-gauge strip across the pedestal width.
    elements.extend([
        rect(148, 414, 410, 470, PanelDark),
        outline(148, 414, 410, 470, Edge),
    ]);
    for index in 0..6 {
        elements.push(gauge(172 + index * 44, 442, 15, 0.9 + index as f32 * 0.8));
    }
}

fn push_center_pedestal(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Shared throttle/radio pedestal between the seats, right of the
    // left-seat commander's eye line.
    elements.extend([
        poly(&[(300, 474), (440, 474), (458, 540), (286, 540)], PanelDark),
        line(300, 474, 286, 520, Edge),
        line(440, 474, 458, 520, Edge),
    ]);
    for row in 0..3 {
        for column in 0..5 {
            let x = 310 + column * 24;
            let y = 482 + row * 16;
            elements.extend([
                rect(x, y, x + 16, y + 10, Black),
                outline(x, y, x + 16, y + 10, PanelLight),
            ]);
        }
    }
}

fn push_side_panels(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Dense Soviet side console strips: rows of small toggle breakers.
    elements.extend([
        poly(&[(0, 330), (70, 302), (120, 540), (0, 540)], PanelDark),
        poly(&[(640, 330), (580, 312), (560, 540), (640, 540)], PanelDark),
    ]);
    for row in 0..7 {
        for column in 0..3 {
            let lx = 18 + column * 24;
            let y = 336 + row * 22;
            elements.extend([
                rect(lx, y, lx + 14, y + 9, Black),
                outline(lx, y, lx + 14, y + 9, PanelLight),
            ]);
        }
    }
    for row in 0..6 {
        for column in 0..2 {
            let rx = 588 + column * 24;
            let y = 340 + row * 22;
            elements.extend([
                rect(rx, y, rx + 14, y + 9, Black),
                outline(rx, y, rx + 14, y + 9, PanelLight),
            ]);
        }
    }
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(224);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_pilot_clusters(&mut elements);
    push_center_pedestal(&mut elements);
    push_side_panels(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: HIP_THEME,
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
