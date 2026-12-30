//! Mi-8MTV Hip.
//!
//! Flight/armament: the rocket truck. Slowest and heaviest of the roster,
//! underpowered at gross weight, but carries the volume fit of history -
//! six UB-32 pods were 192 S-5 rockets, and forty-eight stations reach the
//! 192-round cap exactly. The real Hip's anti-tank weapon was the manually
//! command-guided Sagger/Falanga, so its ATGM class uses the beam-riding
//! behavior with a sixteen-round cap - though the default stays the
//! rocket-pod loadout that defines the airframe.
//!
//! The gunship-cannon fit: a deliberately reduced-rate cadence (about two
//! and a half acceptance windows a second) with a heavy 15-payload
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
    gauge, line, outline, poly, rect, thick_line, CockpitElement, CockpitLayout,
    CockpitPlan, CockpitTheme, DesignRect, Paint, PanelExtension,
};
use crate::{caps, deg, gear_underside_for_depth, scale, stealth_floor_feet, AircraftSpec, CockpitSpec};
use cg_core::VehicleProfile;

pub const ID: &str = "mi8";
pub const DISPLAY_NAME: &str = "Mi-8MTV Hip";

pub fn profile() -> VehicleProfile {
    let store_caps = caps(1200, 192, 16);
    VehicleProfile {
        model_asset: "MI8.AI",
        retractable_gear: false,
        internal_bay: false,
        efams_capable: false,
        // Side-by-side cockpit, commander in the LEFT seat - negative is left.
        seat_lateral_offset: -290000,
        base_hardpoints: 48,
        efams_hardpoints: 0,
        hardpoint_count: 4,
        hull_override: Some(40),
        trainable_cannon: false,
        cannon_fixed_arc: deg(3.0),
        // The Sagger/Falanga lineage was manually command-guided, so the
        // Hip's ATGM class uses the beam-riding behavior. The sixteen-round
        // cap keeps the missile fit secondary to the rocket-truck identity.
        beam_riding_atgm: true,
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
        pedal_gain: 3104,
        flapback_onset: 182736,
        flapback_strong_onset: 197109,
        flapback_bias: -5965232,
        flapback_bias_strong: -23860928,
        wind_scale: scale(0.6),
        turbulence_scale: scale(0.65),
        ceiling_altitude: 108422758,
        detection_scale: scale(1.152),
        // Same flying-barn floor as the Hind: the Hip never masks below 360 ft.
        stealth_floor: stealth_floor_feet(360.0),
        sensor_range_scale: scale(0.9),
        cannon_payload: 25,
        cannon_sound: "TANKBOOM.WAV",
        cannon_rof_scale: scale(0.325),
        store_caps,
        // ATGMs are available up to the sixteen-round cap, but the Hip's
        // identity is the rocket truck: the default stays the historical
        // 192-round pod loadout.
        default_ordnance_loadout: Some(cg_core::OrdnanceLoadout {
            rockets: 192,
            stingers: 0,
            hellfires: 0,
        }),
        cannon_fire_control_refresh_period: 1,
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

// The panel assembly sits low in the frame: the Hip's dashboard top edge
// is well below the pilot's eye line so the commander sees over it through
// the lower windshield panes. Ten percent of the design height.
pub const PANEL_DROP: i32 = 48;

pub const COCKPIT_LAYOUT: CockpitLayout = CockpitLayout {
    design_width: 640,
    design_height: 480,
    world_bottom: 330,
    left_display: DesignRect::new(136, 306 + PANEL_DROP, 116, 92),
    right_display: DesignRect::new(388, 306 + PANEL_DROP, 116, 92),
    rotor_instrument_fill_height: true,
    extend_aperture_to_frame_bottom: true,
    panel_extension: PanelExtension::RepeatBottomRow,
};

/// Translate every y coordinate of one element downward by the panel drop.
/// Applied to the panel assembly only; the canopy frame members are
/// airframe structure and stay put.
fn drop_element_y(element: &mut CockpitElement, dy: i32) {
    match element {
        CockpitElement::FillPolygon { points, .. }
        | CockpitElement::SurfaceNoiseInPolygon { points, .. }
        | CockpitElement::ErasePolygon { points } => {
            for point in points.iter_mut() {
                point.1 += dy;
            }
        }
        CockpitElement::Rect { y0, y1, .. }
        | CockpitElement::RectOutline { y0, y1, .. }
        | CockpitElement::HazardStripes { y0, y1, .. }
        | CockpitElement::SurfaceNoise { y0, y1, .. } => {
            *y0 += dy;
            *y1 += dy;
        }
        CockpitElement::Line { y0, y1, .. }
        | CockpitElement::ThickLine { y0, y1, .. }
        | CockpitElement::RivetLine { y0, y1, .. } => {
            *y0 += dy;
            *y1 += dy;
        }
        CockpitElement::Circle { cy, .. }
        | CockpitElement::Ring { cy, .. }
        | CockpitElement::Gauge { cy, .. } => {
            *cy += dy;
        }
        CockpitElement::AttitudeGauge { cy, .. } => {
            *cy += dy;
        }
        // The bezel rectangles are copied from the cockpit layout, which
        // already carries the panel drop - shifting them again would land
        // the frames below the live displays they surround.
        CockpitElement::DisplayBezel { .. } => {}
        CockpitElement::StaticText { y, .. } => {
            *y += dy;
        }
    }
}

fn push_canopy(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Regular faceted greenhouse: one continuous brow rail across the full
    // width where the sloped upper panes meet the near-vertical windshield,
    // five vertical posts subdividing the panes below it, and short diagonals
    // tying the brow ends up into the overhead panel corners. Every member
    // terminates on another member - the frame reads as one welded lattice.
    elements.extend([
        // Brow rail, shallowly arched: continuous edge to edge.
        thick_line(0, 88, 320, 74, 5, Rubber),
        thick_line(320, 74, 640, 88, 5, Rubber),
        // Corner braces from the brow ends up into the overhead panel
        // corners, closing the triangular upper side panes.
        thick_line(0, 88, 116, 24, 6, Rubber),
        thick_line(640, 88, 524, 24, 6, Rubber),
        // Additional diagonal subdividing the left upper pane: from the
        // brow rail up-left into the corner brace.
        thick_line(240, 78, 100, 33, 5, Rubber),
        // Side posts sloping outward down the frame edges into the panel
        // corners.
        thick_line(0, 88, 30, 340, 8, Rubber),
        thick_line(640, 88, 610, 340, 8, Rubber),
        // Five vertical posts from the overhead panel underside down through
        // the lower glass to the dropped panel top: strong center divider,
        // slimmer intermediates at the pane breaks.
        thick_line(320, 24, 320, 342, 8, Rubber),
        thick_line(152, 24, 160, 338, 5, Rubber),
        thick_line(488, 24, 480, 338, 5, Rubber),
        thick_line(236, 24, 240, 340, 5, Rubber),
        thick_line(404, 24, 400, 340, 5, Rubber),
    ]);
    // Overhead switch panel across the brow.
    elements.extend([
        poly(&[(150, -8), (546, -8), (546, 26), (110, 26)], PanelDark),
        line(110, 26, 530, 26, Rubber),
    ]);
    for index in 0..12 {
        let x = 160 + index * 28;
        elements.push(rect(x, 8, x + 16, 18, if index % 3 == 0 { PanelLight } else { Black }));
    }
}

fn push_panel_shell(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The panel runs past the design edge into the left margin so the
    // commander's station continues all the way across the vacated strip
    // once the art shifts right for the left seat.
    let contour = [
        (-130, 312),
        (-80, 306),
        (-30, 300),
        (0, 296),
        (30, 292),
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
        (-130, 540),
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
    for pair in contour[..15].windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        elements.push(line(x0, y0, x1, y1, Rubber));
    }
}

fn push_center_opening(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The Mi-8 windshield panes continue down between the two crew
    // stations: the middle of the panel is open glass. Erase a trapezoid
    // widening toward the brow. Its top corners clear the inboard bezels.
    elements.push(CockpitElement::ErasePolygon {
        points: vec![(267, 296), (373, 296), (352, 540), (288, 540)],
    });
    elements.extend([
        thick_line(267, 296, 288, 540, 5, Rubber),
        thick_line(373, 296, 352, 540, 5, Rubber),
        line(271, 300, 292, 536, Edge),
        line(369, 300, 348, 536, Edge),
        // The windshield center divider continues down the open glass into
        // the console column top - drawn after the erase so it survives.
        thick_line(320, 298, 320, 430, 6, Rubber),
        // Narrow shared console column low in the opening.
        poly(&[(292, 430), (348, 430), (356, 540), (284, 540)], PanelDark),
        line(292, 430, 284, 520, Edge),
        line(348, 430, 356, 520, Edge),
    ]);
    for row in 0..4 {
        let y = 442 + row * 22;
        elements.extend([
            rect(300, y, 316, y + 10, Black),
            outline(300, y, 316, y + 10, PanelLight),
            rect(324, y, 340, y + 10, Black),
            outline(324, y, 340, y + 10, PanelLight),
        ]);
    }
}

fn push_pilot_clusters(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Analog gauge strips below each crew station's display.
    for display in [COCKPIT_LAYOUT.left_display, COCKPIT_LAYOUT.right_display] {
        let x0 = display.x - 3;
        elements.extend([
            rect(x0, 410, x0 + 122, 472, PanelDark),
            outline(x0, 410, x0 + 122, 472, Edge),
        ]);
        for index in 0..4 {
            elements.push(gauge(x0 + 18 + index * 29, 440, 12, 0.6 + index as f32 * 0.9));
        }
    }
    // Copilot-side auxiliary gauges stacked right of the right display.
    for row in 0..2 {
        for column in 0..2 {
            elements.push(gauge(
                566 + column * 34,
                330 + row * 34,
                13,
                0.4 + (row * 2 + column) as f32 * 0.8,
            ));
        }
    }
}

fn push_side_panels(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // Dense Soviet side console strips: rows of small toggle breakers. The
    // left strip runs past the design edge along the extended panel, its top
    // edge sloping down toward the door.
    elements.extend([
        poly(&[(-130, 360), (70, 302), (120, 540), (-130, 540)], PanelDark),
        poly(&[(640, 330), (580, 312), (560, 540), (640, 540)], PanelDark),
    ]);
    for row in 0..7 {
        for column in 0..9 {
            let lx = -110 + column * 24;
            let y = 336 + row * 22;
            // Breakers stay below the sloping console top edge.
            let top_edge = 360 - (lx + 7 + 130) * 29 / 100;
            if y <= top_edge + 2 {
                continue;
            }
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

fn push_side_wrap(elements: &mut Vec<CockpitElement>) {
    use Paint::*;
    // The overhead switch bank turns into the side-window header. The
    // sloping jamb lands on a raised sill above the left breaker bank.
    elements.extend([
        poly(&[(-152, -8), (171, -8), (110, 26), (38, 66), (0, 88),
            (-75, 106), (-152, 145)], PanelDark),
        poly(&[(-152, 127), (-79, 94), (-5, 77), (38, 60), (0, 88),
            (-75, 106), (-152, 145)], Panel),
        thick_line(0, 88, -75, 106, 8, Rubber),
        thick_line(-75, 106, -152, 145, 8, Rubber),
        poly(&[(-83, 103), (-72, 100), (-53, 225), (-30, 365),
            (-46, 370), (-67, 227)], Rubber),
        thick_line(-77, 111, -37, 364, 3, Panel),
        poly(&[(-152, 397), (-45, 358), (30, 337), (73, 344), (-44, 380),
            (-152, 425)], PanelDark),
        thick_line(-152, 397, -45, 358, 7, Rubber),
        thick_line(-45, 358, 30, 337, 7, Rubber),
    ]);
    for (x, y) in [(-108, 91), (-76, 75), (-44, 66), (-12, 58), (20, 45)] {
        elements.push(rect(x, y, x + 20, y + 8, Black));
    }
}

pub fn cockpit_plan() -> CockpitPlan {
    let mut elements = Vec::with_capacity(224);
    push_canopy(&mut elements);
    // Everything after the canopy is the panel assembly, which rides low in
    // the frame so the commander sees over it: the whole assembly drops
    // together, bezels excepted because their layout rectangles already
    // carry the drop.
    // The door frame and sill are cockpit-side structure, not part of
    // the dropping instrument panel: they join the canopy before the drop
    // split so the lattice joints line up.
    push_side_wrap(&mut elements);
    let panel_start = elements.len();
    push_panel_shell(&mut elements);
    // The center glass erase follows the shell so the opening cuts through
    // the panel fill; the clusters then paint inside the two crew stations.
    push_center_opening(&mut elements);
    push_pilot_clusters(&mut elements);
    push_side_panels(&mut elements);
    elements.extend([
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.left_display,
        },
        CockpitElement::DisplayBezel {
            display: COCKPIT_LAYOUT.right_display,
        },
    ]);
    for element in &mut elements[panel_start..] {
        drop_element_y(element, PANEL_DROP);
    }
    CockpitPlan {
        theme: HIP_THEME,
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
