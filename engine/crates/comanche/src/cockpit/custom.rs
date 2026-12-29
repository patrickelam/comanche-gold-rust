//! Registry and integration seam for procedural forward cockpits.
//!
//! The retail Comanche cockpit remains the canonical byte-decoded PCX path.
//! Non-retail cockpits are original vector-art profiles built from two pieces:
//!
//! - a resolution-independent [`cockpit_plan::CockpitLayout`] contract that
//!   defines the outside-world aperture and the two live MFD rectangles;
//! - a decorative [`cockpit_plan::CockpitPlan`] assembled from reusable vector
//!   primitives.
//!
//! Adding another cockpit therefore means adding a style enum/config alias, a
//! profile module that supplies those two pieces, and one registry arm here.
//! Mission rendering does not need to learn new per-aircraft display offsets.
//!
//! [`cockpit_plan::CockpitLayout`]: crate::cockpit_plan::CockpitLayout
//! [`cockpit_plan::CockpitPlan`]: crate::cockpit_plan::CockpitPlan

use crate::cli_config::CockpitStyle;
use crate::cockpit_plan::{scale_design_length, scale_design_rect, CockpitLayout, CockpitPlan};
use crate::{cockpit_light, hud, mfd};

/// Complete procedural cockpit profile. The layout is copied because it is a
/// small value-type contract used every frame; the vector plan is built only
/// when panel art is generated or rebuilt for a resolution change.
pub(crate) struct CustomCockpitProfile {
    pub layout: CockpitLayout,
    build_plan: fn() -> CockpitPlan,
}

impl CustomCockpitProfile {
    fn plan(&self) -> CockpitPlan {
        (self.build_plan)()
    }
}

/// Resolve the procedural profile for a non-retail cockpit style. The
/// cockpit content lives in the airframe's cg-aircraft module: the style
/// enum names the airframe family, and its spec carries the layout
/// contract plus the plan builder. `Comanche` intentionally has no
/// profile: its layout remains the oracle marker scan.
pub(crate) fn custom_profile_for_style(style: CockpitStyle) -> Option<CustomCockpitProfile> {
    let id = match style {
        CockpitStyle::Comanche => return None,
        CockpitStyle::Apache => "apache",
        CockpitStyle::Havoc => "havoc",
        CockpitStyle::Hind => "hind",
        CockpitStyle::Tiger => "tiger",
        CockpitStyle::Rooivalk => "rooivalk",
        CockpitStyle::Scobra => "scobra",
        CockpitStyle::Werewolf => "werewolf",
        CockpitStyle::Gazelle => "gazelle",
        CockpitStyle::Blackhawk => "blackhawk",
        CockpitStyle::Mi8 => "mi8",
    };
    let cockpit = cg_aircraft::resolve(id).and_then(|spec| spec.cockpit)?;
    Some(CustomCockpitProfile {
        layout: cockpit.layout,
        build_plan: cockpit.build_plan,
    })
}

/// Viewport geometry for one cockpit family. Stock rectangles remain the
/// byte-decoded retail marker scans; procedural families derive their world
/// aperture and both live MFD rectangles from their single layout contract.
pub(crate) fn viewport_rects_for_style(
    style: CockpitStyle,
    width: i32,
    height: i32,
    seat_lateral: i32,
) -> mfd::CockpitViewportRects {
    let mut rects = mfd::cockpit_viewport_rects(width, height);
    let Some(profile) = custom_profile_for_style(style) else {
        return rects;
    };
    let layout = profile.layout;
    rects.forward_world = mfd::Rect {
        x: 0,
        y: 0,
        w: width,
        h: scale_design_length(layout.world_bottom, height, layout.design_height),
    };
    // The live display content moves with the shifted panel artwork: the MFD
    // screens are physically part of the airframe-fixed panel, so a lateral
    // seat displaces them exactly like the surrounding bezels.
    let shift = crate::cockpit_plan::seat_art_shift_px(seat_lateral, width.max(0) as usize);
    rects.left_panel = scale_design_rect(&layout, layout.left_display, width, height);
    rects.left_panel.x += shift;
    rects.right_panel = scale_design_rect(&layout, layout.right_display, width, height);
    rects.right_panel.x += shift;
    rects
}

/// Whether this cockpit family wants the rotor-instrument page to fill its
/// display rectangle rather than preserve the retail page's internal aspect.
pub(crate) fn rotor_instrument_fill_height(style: CockpitStyle) -> bool {
    custom_profile_for_style(style)
        .map(|profile| profile.layout.rotor_instrument_fill_height)
        .unwrap_or(false)
}

/// Whether this cockpit family's artwork carries transparent openings below
/// the world aperture bottom (chin/foot windows), requiring the world render
/// to extend its clipped aperture to the frame bottom.
pub(crate) fn aperture_extends_to_frame_bottom(style: CockpitStyle) -> bool {
    custom_profile_for_style(style)
        .map(|profile| profile.layout.extend_aperture_to_frame_bottom)
        .unwrap_or(false)
}

/// Build a procedural panel in the tokenized representation consumed by the
/// oracle cockpit compositor. Returns `None` for the retail Comanche style so
/// callers cannot accidentally replace the byte-exact PCX path.
pub(crate) fn build_panel_for_style(
    style: CockpitStyle,
    width: usize,
    height: usize,
    palette: &[[u8; 3]; 256],
    fonts: &hud::HudFonts,
    adaptation: (u8, u8, [u8; 3]),
    seat_lateral: i32,
) -> Option<cockpit_light::CockpitPanel> {
    let profile = custom_profile_for_style(style)?;
    let plan = profile.plan();
    let forward_extra_rows = (height + 16) >> 5;
    let packed_height = height + forward_extra_rows;
    let shift = crate::cockpit_plan::seat_art_shift_px(seat_lateral, width);
    // The strip vacated by the seat shift can only be filled by artwork that
    // originated beyond the design edge, so the canvas renders one shift-
    // width margin on each side; the horizontal shift then pulls the wrap-
    // around structure into the vacated strip instead of transparency.
    let margin = shift.unsigned_abs() as usize;
    let canvas_width = width + 2 * margin;
    let (mut normal, mut zones) = crate::cockpit_plan::render_plan_margined(
        &profile.layout,
        &plan,
        width,
        height,
        margin,
        palette,
        fonts,
        adaptation,
    );
    crate::cockpit_plan::shift_rows_horizontal(&mut normal, canvas_width, shift);
    crate::cockpit_plan::shift_rows_horizontal(&mut zones, canvas_width, shift);
    let normal = crate::cockpit_plan::crop_rows_horizontal(&normal, canvas_width, margin, width);
    let zones = crate::cockpit_plan::crop_rows_horizontal(&zones, canvas_width, margin, width);
    Some(cockpit_light::build_panel(
        width,
        packed_height,
        forward_extra_rows * width,
        &normal,
        &zones,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> [[u8; 3]; 256] {
        let mut palette = [[0u8; 3]; 256];
        for index in 1..256 {
            let value = index as u8;
            palette[index] = [value, value, value];
        }
        palette[200] = [0, 255, 0];
        palette
    }

    fn empty_fonts() -> hud::HudFonts {
        hud::HudFonts {
            hud8: None,
            hud12: None,
            hud16: None,
            hud24: None,
            hud32: None,
        }
    }

    #[test]
    fn custom_profiles_define_valid_nonoverlapping_dual_display_layouts() {
        for style in [
            CockpitStyle::Apache,
            CockpitStyle::Havoc,
            CockpitStyle::Hind,
            CockpitStyle::Tiger,
            CockpitStyle::Rooivalk,
            CockpitStyle::Scobra,
            CockpitStyle::Werewolf,
            CockpitStyle::Gazelle,
            CockpitStyle::Blackhawk,
            CockpitStyle::Mi8,
        ] {
            let profile = custom_profile_for_style(style).expect("custom cockpit profile");
            let layout = profile.layout;
            assert!(layout.design_width > 0 && layout.design_height > 0);
            assert!(layout.world_bottom > 0 && layout.world_bottom < layout.design_height);
            for display in [layout.left_display, layout.right_display] {
                assert!(display.w > 0 && display.h > 0);
                assert!(display.x >= 0 && display.x + display.w <= layout.design_width);
                assert!(display.y >= 0);
                assert!(display.y + display.h <= layout.design_height);
            }
            let left_end = layout.left_display.x + layout.left_display.w;
            let right_end = layout.right_display.x + layout.right_display.w;
            assert!(
                left_end <= layout.right_display.x || right_end <= layout.left_display.x,
                "forward cockpit display slots must not overlap horizontally"
            );
        }
    }

    #[test]
    fn apache_rectangles_match_reference_layout_at_640x480() {
        let rects = viewport_rects_for_style(CockpitStyle::Apache, 640, 480, 0);
        assert_eq!(rects.forward_world.h, 370);
        assert_eq!((rects.left_panel.x, rects.left_panel.y), (148, 330));
        assert_eq!((rects.left_panel.w, rects.left_panel.h), (124, 122));
        assert_eq!((rects.right_panel.x, rects.right_panel.y), (367, 330));
        assert_eq!((rects.right_panel.w, rects.right_panel.h), (124, 122));
    }

    #[test]
    fn apache_display_slots_scale_together_at_high_resolution() {
        let rects = viewport_rects_for_style(CockpitStyle::Apache, 1900, 1200, 0);
        assert_eq!(rects.forward_world.h, 925);
        assert_eq!((rects.left_panel.x, rects.left_panel.y), (439, 825));
        assert_eq!((rects.left_panel.w, rects.left_panel.h), (369, 305));
        assert_eq!((rects.right_panel.x, rects.right_panel.y), (1089, 825));
        assert_eq!((rects.right_panel.w, rects.right_panel.h), (369, 305));
    }

    #[test]
    fn stock_comanche_layout_is_not_rewritten_by_custom_registry() {
        let stock = mfd::cockpit_viewport_rects(640, 480);
        assert_eq!(viewport_rects_for_style(CockpitStyle::Comanche, 640, 480, 0), stock);
    }

    #[test]
    fn apache_panel_has_transparent_displays_and_opaque_console() {
        let palette = test_palette();
        let fonts = empty_fonts();
        let profile = custom_profile_for_style(CockpitStyle::Apache).unwrap();
        let plan = profile.plan();
        let (normal, zones) = crate::cockpit_plan::render_plan(
            &profile.layout,
            &plan,
            640,
            480,
            &palette,
            &fonts,
            (128, 128, [128; 3]),
        );
        let at = |x: usize, y: usize| normal[y * 640 + x];
        assert_eq!(at(200, 350), 0, "left CRT aperture stays transparent");
        assert_eq!(at(420, 350), 0, "right CRT aperture stays transparent");
        assert_ne!(at(320, 470), 0, "lower center console is opaque");
        assert_ne!(at(150, 100), 0, "sloping left canopy pillar is opaque");
        assert_eq!(at(320, 100), 0, "center windscreen remains open");
        assert_eq!(at(200, 100), 0, "left windscreen remains open");
        for x in [210, 213, 214, 426, 427, 430] {
            assert_ne!(at(x, 470), 0);
            assert_eq!(zones[470 * 640 + x], 1, "flat console has no zone seams");
        }
        let display = profile.layout.left_display;
        let mid_x = display.x + display.w / 2;
        let mid_y = display.y + display.h / 2;
        let zone = |x: i32, y: i32| zones[y as usize * 640 + x as usize];
        assert_eq!(zone(display.x - 4, mid_y), 3);
        assert_eq!(zone(display.x + display.w + 4, mid_y), 2);
        assert_eq!(zone(mid_x, display.y - 4), 4);
        assert_eq!(zone(mid_x, display.y + display.h + 4), 5);
        assert_eq!(zone(mid_x, mid_y), 0, "live MFD does not carry a panel zone");
        assert!(zones
            .iter()
            .zip(normal.iter())
            .all(|(&zone, &pixel)| pixel == 0 || zone != 0));
    }

    #[test]
    fn display_hole_centers_match_viewport_rectangles_at_nonreference_size() {
        let palette = test_palette();
        let fonts = empty_fonts();
        let profile = custom_profile_for_style(CockpitStyle::Apache).unwrap();
        let plan = profile.plan();
        let (width, height) = (1024usize, 768usize);
        let (normal, _zones) = crate::cockpit_plan::render_plan(
            &profile.layout,
            &plan,
            width,
            height,
            &palette,
            &fonts,
            (128, 128, [128; 3]),
        );
        let rects =
            viewport_rects_for_style(CockpitStyle::Apache, width as i32, height as i32, 0);
        for rect in [rects.left_panel, rects.right_panel] {
            let x = (rect.x + rect.w / 2) as usize;
            let y = (rect.y + rect.h / 2) as usize;
            assert_eq!(normal[y * width + x], 0, "display center remains transparent");
        }
    }

    #[test]
    fn lateral_seat_shifts_display_rectangles_opposite_the_seat() {
        // Blackhawk-class right-seat offset: the panel and its live display
        // rectangles move left; a left-seat offset moves them right. Zero
        // preserves the centerline layout exactly.
        let right_seat = viewport_rects_for_style(CockpitStyle::Blackhawk, 640, 480, 150_000);
        let centerline = viewport_rects_for_style(CockpitStyle::Blackhawk, 640, 480, 0);
        let left_seat = viewport_rects_for_style(CockpitStyle::Blackhawk, 640, 480, -150_000);
        assert!(right_seat.left_panel.x < centerline.left_panel.x);
        assert!(right_seat.right_panel.x < centerline.right_panel.x);
        assert!(left_seat.left_panel.x > centerline.left_panel.x);
        assert_eq!(
            centerline.left_panel.x - right_seat.left_panel.x,
            left_seat.left_panel.x - centerline.left_panel.x,
            "shift magnitude mirrors for symmetric seat offsets"
        );
    }

    #[test]
    fn shifted_panel_display_holes_still_align_with_shifted_rectangles() {
        let palette = test_palette();
        let fonts = empty_fonts();
        let profile = custom_profile_for_style(CockpitStyle::Blackhawk).unwrap();
        let plan = profile.plan();
        let (width, height) = (640usize, 480usize);
        let seat = 150_000;
        let (mut normal, _zones) = crate::cockpit_plan::render_plan(
            &profile.layout,
            &plan,
            width,
            height,
            &palette,
            &fonts,
            (128, 128, [128; 3]),
        );
        let shift = crate::cockpit_plan::seat_art_shift_px(seat, width);
        crate::cockpit_plan::shift_rows_horizontal(&mut normal, width, shift);
        let rects = viewport_rects_for_style(CockpitStyle::Blackhawk, 640, 480, seat);
        assert_ne!(shift, 0, "nonzero lateral produces a nonzero shift");
        for rect in [rects.left_panel, rects.right_panel] {
            let x = (rect.x + rect.w / 2) as usize;
            let y = (rect.y + rect.h / 2) as usize;
            assert_eq!(
                normal[y * width + x],
                0,
                "shifted display center remains transparent at the shifted rectangle"
            );
        }
    }

    #[test]
    fn night_adaptation_casts_procedural_theme_colors() {
        // C1M2-class night adaptation: deep green color cast. Procedural
        // cockpit pens must acquire the cast exactly like the retail PCX
        // artwork palettes do - before adaptation the neutral gray panel
        // colors matched into the master palette unmodified.
        let mut palette = [[0u8; 3]; 256];
        for index in 1..256 {
            let value = index as u8;
            palette[index] = [value, value, value];
        }
        palette[77] = [40, 120, 60];
        let theme = crate::cockpit_canvas::CockpitTheme {
            black: [10, 10, 12],
            panel_dark: [32, 34, 38],
            panel: [48, 50, 54],
            panel_light: [70, 72, 76],
            edge: [90, 92, 96],
            rubber: [20, 20, 22],
            green: [60, 220, 90],
            green_dim: [30, 110, 45],
            amber: [230, 170, 40],
            red: [220, 60, 40],
            white: [220, 220, 220],
        };
        let day = crate::cockpit_canvas::Pens::resolve(&palette, &theme, (128, 128, [128; 3]));
        let night = crate::cockpit_canvas::Pens::resolve(&palette, &theme, (90, 129, [60, 180, 80]));
        assert_ne!(
            day.panel, night.panel,
            "night adaptation recolors even neutral panel grays"
        );
    }
}
