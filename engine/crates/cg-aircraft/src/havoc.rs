//! Mi-28 Havoc.
//!
//! Flight/armament: the Russian Apache analog. Widest gun traverse of the
//! roster but a shallow magazine - the real Mi-28 carries only 250 rounds.
//! Twenty stations of rocket volume - slot loads reach the 80-round cap
//! exactly. Soviet airframes never fielded the Hellfire: the class is both
//! capped at zero and removed from weapon selection entirely.
//!
//! Cockpit composition mixing the era game-reference layout with real
//! Mi-28N photography: cyan/turquoise Soviet side consoles, a dark central
//! instrument slab, the prominent HUD combiner glass frame rising out of
//! the glareshield center, analog gauges on the left, and the weapons
//! panel on the right. The live displays sit low in the center slab.

use crate::cockpit::{
    circle, gauge, line, outline, poly, rect, ring, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, AircraftSpec, CockpitSpec};
use cg_core::sim::weapon_toggle;
use cg_core::VehicleProfile;

pub const ID: &str = "havoc";
pub const DISPLAY_NAME: &str = "Mi-28 Havoc";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "HAVOC.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        base_hardpoints: 20,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(38),
        disabled_weapons: weapon_toggle::HELLFIRES,
        cannon_sound: "GUN.WAV",
        // habh_bod.3do: chin-gun attachment 7, pylon pair 5/6, outers estimated.
        gun_mount_attachment: [-4696, -765986, -659190],
        ordnance_attachments: [
            [-538368, 58540, -449931],
            [539056, 58540, -449931],
            [-861389, 58540, -449931],
            [862490, 58540, -449931],
        ],
        // habh_bod header lower extent: 12.2 ft.
        gear_underside: gear_underside_for_depth(1061703),
        gravity_bias: -2173,
        lift_scale: scale(1.4),
        cyclic_gain: 93389,
        attitude_spring_rate: 6,
        flapback_onset: 235633,
        flapback_strong_onset: 254166,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.8),
        turbulence_scale: scale(0.8),
        ceiling_altitude: 123207680,
        detection_scale: scale(1.04),
        sensor_range_scale: scale(1.1),
        gun_azimuth_min: -deg(110.0),
        gun_azimuth_max: deg(110.0),
        gun_elevation_min: -deg(40.0),
        gun_elevation_max: deg(13.0),
        cannon_payload: 5,
        cannon_rof_scale: scale(0.9),
        store_caps: caps(250, 80, 0),
        cannon_fire_control_refresh_period: 4,
        ..VehicleProfile::COMANCHE
    }
}

const HAVOC_THEME: CockpitTheme = CockpitTheme {
    black: [5, 7, 8],
    panel_dark: [15, 40, 42],
    panel: [26, 96, 100],
    panel_light: [66, 146, 148],
    edge: [150, 156, 148],
    rubber: [8, 10, 11],
    green: [90, 255, 104],
    green_dim: [19, 126, 48],
    amber: [255, 190, 38],
    red: [232, 54, 36],
    white: [224, 226, 210],
};

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 330,
    left_display: DesignRect::new(202, 336, 112, 92),
    right_display: DesignRect::new(326, 336, 112, 92),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Angular armored greenhouse: converging flat-pane frames at the edges
    // only. The forward view stays completely open above the HUD - the
    // reference shows no crossbar or center post, just the wide armored
    // side panes sweeping in.
    elements.extend([
        thick_line(20, 170, 90, 50, 8, Rubber),
        thick_line(90, 50, 170, 0, 7, Rubber),
        thick_line(620, 170, 550, 50, 8, Rubber),
        thick_line(550, 50, 470, 0, 7, Rubber),
    ]);
    for (x, y) in [(66, 92), (128, 24), (574, 92), (512, 24)] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_hud_combiner(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The signature HUD combiner of the reference: a compact framed glass
    // panel rising from the glareshield center, with the rounded cowl
    // housing over the top. The pillars are slim, the glass wide, and the
    // whole unit reads as cockpit equipment rather than architecture.
    elements.extend([
        // Side pillars.
        poly(&[(262, 330), (262, 216), (270, 186), (282, 186), (276, 218), (276, 330)], PanelDark),
        poly(&[(378, 330), (378, 216), (370, 186), (358, 186), (364, 218), (364, 330)], PanelDark),
        // Rounded top cowl spanning the pillars.
        poly(
            &[
                (270, 190),
                (284, 168),
                (300, 158),
                (340, 158),
                (356, 168),
                (370, 190),
                (364, 196),
                (352, 178),
                (338, 170),
                (302, 170),
                (288, 178),
                (276, 196),
            ],
            Rubber,
        ),
        // Glass edge highlight: a hairline around the combiner pane.
        line(276, 218, 276, 322, Edge),
        line(364, 218, 364, 322, Edge),
        line(278, 216, 362, 216, Edge),
        // Projector base box on the glareshield.
        rect(268, 322, 372, 340, Rubber),
        outline(268, 322, 372, 340, PanelDark),
        circle(262, 330, 3, Edge),
        circle(378, 330, 3, Edge),
    ]);
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 356),
        (30, 352),
        (70, 344),
        (115, 334),
        (160, 328),
        (480, 328),
        (525, 334),
        (570, 344),
        (610, 352),
        (640, 356),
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
    let main_panel: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 24 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel.clone(),
            paint: PanelDark,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: main_panel,
            spacing: 8,
            seed: 0x1a28_00a1,
            dark: Black,
            light: PanelDark,
        },
    ]);
    for pair in contour[..10].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
}

fn push_left_instruments(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Analog flight cluster on cyan enamel left of the displays.
    elements.extend([
        rect(92, 336, 196, 442, Panel),
        outline(92, 336, 196, 442, Edge),
    ]);
    for row in 0..2 {
        for column in 0..2 {
            elements.push(gauge(120 + column * 48, 362 + row * 42, 17, 0.5 + (row * 2 + column) as f32 * 0.85));
        }
    }
    for column in 0..3 {
        elements.extend([
            rect(102 + column * 32, 424, 126 + column * 32, 436, Black),
            outline(102 + column * 32, 424, 126 + column * 32, 436, PanelLight),
        ]);
    }
}

fn push_right_weapons_panel(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Red-lit weapons/ordnance panel right of the displays on cyan enamel.
    elements.extend([
        rect(444, 336, 548, 442, Panel),
        outline(444, 336, 548, 442, Edge),
        rect(458, 350, 534, 402, Black),
        outline(458, 350, 534, 402, Red),
    ]);
    for row in 0..3 {
        for column in 0..4 {
            let x = 466 + column * 17;
            let y = 358 + row * 14;
            elements.push(rect(x, y, x + 11, y + 8, if row == 1 { Red } else { PanelDark }));
        }
    }
    for column in 0..3 {
        elements.extend([
            rect(456 + column * 30, 416, 478 + column * 30, 430, Black),
            outline(456 + column * 30, 416, 478 + column * 30, 430, PanelLight),
        ]);
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(160, 448, 480, 480, Panel),
        outline(160, 448, 480, 480, Edge),
        poly(&[(256, 484), (384, 484), (396, 540), (244, 540)], PanelDark),
        circle(320, 506, 14, Black),
        ring(320, 506, 14, Rubber),
        poly(
            &[(314, 494), (326, 494), (330, 518), (336, 540), (304, 540), (310, 518)],
            Rubber,
        ),
    ]);
    for index in 0..8 {
        let x = 176 + index * 38;
        elements.extend([
            rect(x, 456, x + 26, 470, Black),
            outline(x, 456, x + 26, 470, PanelLight),
        ]);
    }
}

fn push_side_consoles(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(&[(0, 366), (60, 344), (110, 540), (0, 540)], Panel),
        poly(&[(640, 366), (580, 344), (530, 540), (640, 540)], Panel),
    ]);
    for row in 0..5 {
        for column in 0..2 {
            let lx = 18 + column * 28;
            let rx = 574 + column * 28;
            let y = 380 + row * 24;
            elements.extend([
                rect(lx, y, lx + 18, y + 10, Black),
                outline(lx, y, lx + 18, y + 10, PanelLight),
                rect(rx, y, rx + 18, y + 10, Black),
                outline(rx, y, rx + 18, y + 10, PanelLight),
            ]);
        }
    }
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(192);
    push_canopy(&mut elements);
    push_hud_combiner(&mut elements);
    push_panel_shell(&mut elements);
    push_left_instruments(&mut elements);
    push_right_weapons_panel(&mut elements);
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
        theme: HAVOC_THEME,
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
