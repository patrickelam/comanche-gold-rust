//! Ka-50 Werewolf.
//!
//! Flight/armament: coaxial rotors - no anti-torque power loss, huge yaw
//! authority, uniquely agile for its size. Twenty stations of rocket volume
//! reach the 80-round cap exactly. No Hellfires: the class is capped at
//! zero and removed from weapon selection. The real Ka-50's 30mm is
//! semi-rigidly mounted on the fuselage's right side; the real traverse is
//! asymmetric (-2.5/+9 azimuth) - the symmetric +/-5 window here is the
//! gameplay concession, nearly fixed in azimuth but with the documented
//! elevation reach.
//!
//! Cockpit composition for the fictional stealth helicopter: angular
//! faceted canopy frames converging toward the brow like an F-117-style
//! flat-pane greenhouse, a dark faceted instrument slab, and green-lit
//! avionics. The two live displays sit deep in the center slab with small
//! auxiliary panels angled toward the pilot.

use crate::cockpit::{
    circle, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout, CockpitPlan,
    CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, AircraftSpec, CockpitSpec};
use cg_core::sim::weapon_toggle;
use cg_core::VehicleProfile;

pub const ID: &str = "werewolf";
pub const DISPLAY_NAME: &str = "Ka-50 Werewolf";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "WEREWOLF.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        base_hardpoints: 20,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(25),
        disabled_weapons: weapon_toggle::HELLFIRES,
        cannon_sound: "GUN.WAV",
        // wwbh_bod.3do: the gun attachment sits off-center right at +205k.
        gun_mount_attachment: [205612, -201735, -635117],
        ordnance_attachments: [
            [-622388, 11914, -652480],
            [624129, 11914, -652480],
            [-995821, 11914, -652480],
            [998606, 11914, -652480],
        ],
        // wwbh_bod header lower extent: 11.1 ft.
        gear_underside: gear_underside_for_depth(966551),
        gravity_bias: -2095,
        lift_scale: scale(1.45),
        cyclic_gain: 122880,
        attitude_spring_rate: 6,
        pedal_gain: 4659,
        flapback_onset: 252464,
        flapback_strong_onset: 272322,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.8),
        turbulence_scale: scale(0.85),
        ceiling_altitude: 118279373,
        detection_scale: scale(1.0),
        gun_azimuth_min: -deg(5.0),
        gun_azimuth_max: deg(5.0),
        gun_elevation_min: -deg(37.0),
        gun_elevation_max: deg(3.5),
        cannon_payload: 5,
        cannon_rof_scale: scale(0.9),
        store_caps: caps(460, 80, 0),
        cannon_fire_control_refresh_period: 4,
        ..VehicleProfile::COMANCHE
    }
}

const WEREWOLF_THEME: CockpitTheme = CockpitTheme {
    black: [4, 5, 7],
    panel_dark: [17, 20, 24],
    panel: [36, 41, 47],
    panel_light: [82, 88, 96],
    edge: [140, 146, 150],
    rubber: [7, 8, 10],
    green: [110, 255, 100],
    green_dim: [24, 128, 46],
    amber: [255, 196, 40],
    red: [226, 50, 36],
    white: [218, 220, 208],
};

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 350,
    left_display: DesignRect::new(108, 322, 128, 96),
    right_display: DesignRect::new(404, 322, 128, 96),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Stealthy faceted greenhouse: strong flat-plane edges converging
    // toward the brow center, zigzag pane joints, heavy lower sill angles.
    // Ka-50-style panoramic visor: one continuous heavy rim forming a wide
    // rounded arch — a gently curved brow across the top flowing into
    // near-vertical side pillars at the screen edges. No center post, no
    // converging facets; the glass is a single open pane.
    let mut brow: Vec<(i32, i32)> = Vec::new();
    for step in 0..=16 {
        let t = step as f32 / 16.0;
        let angle = std::f32::consts::PI * (1.0 - t);
        let x = 320 + (284.0 * angle.cos()) as i32;
        let y = 64 - (46.0 * angle.sin()) as i32;
        brow.push((x, y));
    }
    for pair in brow.windows(2) {
        elements.push(thick_line(pair[0].0, pair[0].1, pair[1].0, pair[1].1, 7, Rubber));
    }
    elements.extend([
        // Side pillars curving from the brow ends down to the lower frame.
        thick_line(36, 64, 18, 160, 8, Rubber),
        thick_line(18, 160, 8, 300, 8, Rubber),
        thick_line(604, 64, 622, 160, 8, Rubber),
        thick_line(622, 160, 632, 300, 8, Rubber),
        // Rounded corner joints where the pillars meet the brow.
        circle(36, 64, 5, Rubber),
        circle(604, 64, 5, Rubber),
    ]);
    for step in 1..8 {
        let t = step as f32 / 8.0;
        let angle = std::f32::consts::PI * (1.0 - t);
        let x = 320 + (284.0 * angle.cos()) as i32;
        let y = 64 - (46.0 * angle.sin()) as i32;
        elements.push(circle(x, y - 2, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Faceted slab: straight-edged angular shoulders rather than curves.
    let contour = [
        (0, 372),
        (40, 362),
        (90, 346),
        (130, 330),
        (180, 318),
        (460, 318),
        (510, 330),
        (550, 346),
        (600, 362),
        (640, 372),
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
        .map(|&(x, y)| (x, if y < 500 { y + 26 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel.clone(),
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: main_panel,
            spacing: 9,
            seed: 0x3e12_e01f,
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

fn push_faceted_trim(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Angular facet seams across the slab echoing the stealth shaping.
    elements.extend([
        line(60, 368, 180, 420, Rubber),
        line(580, 368, 460, 420, Rubber),
        line(180, 420, 460, 420, Rubber),
        poly(
            &[
                (150, 308),
                (490, 308),
                (516, 320),
                (524, 334),
                (512, 340),
                (494, 324),
                (484, 318),
                (156, 318),
                (146, 324),
                (128, 340),
                (116, 334),
                (124, 320),
            ],
            Rubber,
        ),
    ]);
}

fn push_side_panels(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Angled auxiliary panels canted toward the pilot on either side of
    // the displays, plus dense edge consoles.
    // Dense edge consoles flanking the outward-offset displays.
    elements.extend([
        poly(&[(0, 390), (58, 366), (100, 540), (0, 540)], PanelDark),
        poly(&[(640, 390), (582, 366), (540, 540), (640, 540)], PanelDark),
    ]);
    for row in 0..4 {
        for column in 0..2 {
            let lx = 18 + column * 26;
            let rx = 572 + column * 26;
            let y = 400 + row * 22;
            elements.extend([
                rect(lx, y, lx + 17, y + 10, Black),
                outline(lx, y, lx + 17, y + 10, PanelLight),
                rect(rx, y, rx + 17, y + 10, Black),
                outline(rx, y, rx + 17, y + 10, PanelLight),
            ]);
        }
    }
}

fn push_center_console(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(&[(240, 424), (400, 424), (414, 540), (226, 540)], PanelDark),
        line(240, 424, 226, 520, Edge),
        line(400, 424, 414, 520, Edge),
    ]);
    for row in 0..3 {
        for column in 0..5 {
            let x = 254 + column * 28;
            let y = 432 + row * 15;
            elements.extend([
                rect(x, y, x + 19, y + 9, Black),
                outline(x, y, x + 19, y + 9, if row == 0 { GreenDim } else { PanelLight }),
            ]);
        }
    }
    elements.extend([
        circle(320, 500, 14, Black),
        CockpitElement::Ring {
            cx: 320,
            cy: 500,
            radius: 14,
            paint: Rubber,
        },
        poly(
            &[(314, 488), (326, 488), (330, 512), (336, 540), (304, 540), (310, 512)],
            Rubber,
        ),
    ]);
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(192);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_faceted_trim(&mut elements);
    push_side_panels(&mut elements);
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
        theme: WEREWOLF_THEME,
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
