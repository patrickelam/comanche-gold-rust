//! AH-1W Super Cobra.
//!
//! Flight/armament: the power monster - best power-to-weight and top speed
//! of the western types, worst service ceiling. Survivability is speed:
//! small, light, thin-skinned. Wide-traverse turret. The AH-1W predates
//! the glass era: its panel is dominated by analog instruments, which
//! shows through in its simpler layout.
//!
//! Cockpit composition using the airframe's 3DO canopy geometry: a narrow
//! faceted greenhouse, paired center windscreen posts, angular side
//! pillars, and an analog-dominant rear-cockpit panel. The two live
//! display apertures remain part of the layout contract even though the
//! historical aircraft was predominantly analog.

use crate::cockpit::{
    circle, line, outline, poly, rect, ring, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, AircraftSpec, CockpitSpec};
use cg_core::VehicleProfile;

pub const ID: &str = "scobra";
pub const DISPLAY_NAME: &str = "AH-1W Super Cobra";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        model_asset: "SCOBRA.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        base_hardpoints: 12,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(15),
        // coah_bod.3do: chin-turret attachment 7, pylon pair 5/6, outers estimated.
        gun_mount_attachment: [0, -1134732, -808120],
        ordnance_attachments: [
            [-409670, -168872, -738588],
            [411848, -168872, -738588],
            [-655472, -168872, -738588],
            [658957, -168872, -738588],
        ],
        // coah_bod header lower extent: 17.3 ft - deepest of the roster.
        gear_underside: gear_underside_for_depth(1508443),
        gravity_bias: -1562,
        lift_scale: scale(1.7),
        cyclic_gain: 113050,
        pedal_gain: 3942,
        flapback_onset: 257274,
        flapback_strong_onset: 277508,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(1.05),
        ceiling_altitude: 79838577,
        detection_scale: scale(0.88),
        sensor_range_scale: scale(1.08),
        gun_azimuth_min: -deg(110.0),
        gun_azimuth_max: deg(110.0),
        gun_elevation_min: -deg(50.0),
        gun_elevation_max: deg(21.0),
        store_caps: caps(750, 76, 8),
        cannon_fire_control_refresh_period: 4,
        ..VehicleProfile::COMANCHE
    }
}

const COBRA_THEME: CockpitTheme = CockpitTheme {
    black: [4, 6, 7],
    panel_dark: [20, 24, 23],
    panel: [42, 47, 44],
    panel_light: [88, 91, 80],
    edge: [146, 137, 108],
    rubber: [8, 11, 12],
    green: [72, 255, 82],
    green_dim: [18, 126, 43],
    amber: [255, 190, 35],
    red: [220, 48, 34],
    white: [220, 218, 196],
};

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 360,
    left_display: DesignRect::new(110, 322, 165, 112),
    right_display: DesignRect::new(365, 322, 165, 112),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: false,
    panel_extension: PanelExtension::RepeatBottomRow,
};

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        poly(
            &[
                (70, 0),
                (112, 0),
                (145, 55),
                (170, 112),
                (198, 178),
                (229, 244),
                (252, 296),
                (224, 296),
                (199, 238),
                (171, 174),
                (143, 111),
                (116, 55),
                (90, 0),
            ],
            PanelDark,
        ),
        poly(
            &[
                (570, 0),
                (528, 0),
                (495, 55),
                (470, 112),
                (442, 178),
                (411, 244),
                (388, 296),
                (416, 296),
                (441, 238),
                (469, 174),
                (497, 111),
                (524, 55),
                (550, 0),
            ],
            PanelDark,
        ),
        poly(
            &[(180, 158), (240, 145), (400, 145), (460, 158), (452, 172), (398, 161), (242, 161), (188, 172)],
            PanelDark,
        ),
        thick_line(191, 162, 240, 149, 2, Rubber),
        thick_line(240, 149, 400, 149, 2, Rubber),
        thick_line(400, 149, 449, 162, 2, Rubber),
    ]);
    for (x, y) in [
        (104, 25),
        (128, 65),
        (150, 110),
        (175, 160),
        (201, 211),
        (229, 260),
        (536, 25),
        (512, 65),
        (490, 110),
        (465, 160),
        (439, 211),
        (411, 260),
    ] {
        elements.push(circle(x, y, 2, Edge));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    let contour = [
        (0, 350),
        (15, 348),
        (35, 341),
        (60, 328),
        (90, 312),
        (120, 301),
        (150, 295),
        (490, 295),
        (520, 301),
        (550, 312),
        (580, 328),
        (605, 341),
        (625, 348),
        (640, 350),
        (640, 540),
        (0, 540),
    ];
    elements.push(poly(&contour, PanelDark));
    let seam: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 13 } else { y }))
        .collect();
    elements.push(CockpitElement::FillPolygon {
        points: seam,
        paint: Rubber,
    });
    let inset: Vec<(i32, i32)> = contour
        .iter()
        .map(|&(x, y)| (x, if y < 500 { y + 18 } else { y }))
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
        .map(|&(x, y)| (x, if y < 500 { y + 40 } else { y }))
        .collect();
    elements.extend([
        CockpitElement::FillPolygon {
            points: main_panel,
            paint: Panel,
        },
        CockpitElement::SurfaceNoiseInPolygon {
            points: inset,
            spacing: 9,
            seed: 0x5c0b_a11,
            dark: PanelDark,
            light: Panel,
        },
        poly(
            &[(95, 287), (545, 287), (572, 302), (584, 328), (574, 343), (553, 319), (530, 307), (110, 307), (87, 319), (66, 343), (56, 328), (68, 302)],
            Rubber,
        ),
        poly(
            &[(110, 293), (530, 293), (552, 305), (560, 321), (548, 325), (527, 313), (113, 313), (92, 325), (80, 321), (88, 305)],
            PanelDark,
        ),
        poly(&[(214, 313), (426, 313), (418, 540), (222, 540)], PanelDark),
        line(214, 313, 222, 520, Edge),
        line(426, 313, 418, 520, Edge),
        poly(&[(0, 386), (54, 356), (92, 540), (0, 540)], PanelDark),
        poly(&[(640, 386), (586, 356), (548, 540), (640, 540)], PanelDark),
        line(0, 356, 640, 356, Rubber),
    ]);
    for (x, y) in [(34, 358), (111, 315), (529, 315), (606, 358)] {
        elements.push(circle(x, y, 3, Edge));
    }
}

fn push_center_instruments(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        rect(195, 299, 445, 318, PanelDark),
        outline(195, 299, 445, 318, Edge),
        circle(320, 309, 9, Black),
        ring(320, 309, 9, Edge),
        rect(286, 438, 354, 477, PanelDark),
        outline(286, 438, 354, 477, Edge),
        rect(296, 443, 344, 454, Black),
        outline(296, 443, 344, 454, Edge),
    ]);
    for index in 0..8 {
        let x = 207 + index * 28;
        elements.extend([
            rect(x, 304, x + 20, 314, Black),
            outline(x, 304, x + 20, 314, PanelLight),
        ]);
    }
    for row in 0..3 {
        for column in 0..4 {
            let x = 294 + column * 14;
            let y = 459 + row * 7;
            elements.push(rect(x, y, x + 10, y + 4, if row == 0 { PanelLight } else { Black }));
        }
    }
}

fn push_side_equipment(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    elements.extend([
        circle(69, 367, 22, Black),
        ring(69, 367, 22, Edge),
        ring(69, 367, 15, PanelDark),
        circle(571, 367, 22, Black),
        ring(571, 367, 22, Edge),
        ring(571, 367, 15, PanelDark),
        rect(22, 405, 84, 466, PanelDark),
        outline(22, 405, 84, 466, Edge),
        rect(556, 405, 618, 466, PanelDark),
        outline(556, 405, 618, 466, Edge),
    ]);
    for row in 0..4 {
        for column in 0..2 {
            let lx = 32 + column * 25;
            let rx = 566 + column * 25;
            let y = 414 + row * 12;
            elements.extend([
                rect(lx, y, lx + 18, y + 7, Black),
                outline(lx, y, lx + 18, y + 7, PanelLight),
                rect(rx, y, rx + 18, y + 7, Black),
                outline(rx, y, rx + 18, y + 7, PanelLight),
            ]);
        }
    }
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(128);
    push_canopy(&mut elements);
    push_panel_shell(&mut elements);
    push_center_instruments(&mut elements);
    push_side_equipment(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    CockpitPlan {
        theme: COBRA_THEME,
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
