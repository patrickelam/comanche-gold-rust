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

/// Resolve the procedural profile for a non-retail cockpit style. `Comanche`
/// intentionally has no profile: its layout remains the oracle marker scan.
pub(crate) fn custom_profile_for_style(style: CockpitStyle) -> Option<CustomCockpitProfile> {
    use crate::cockpit as cockpit_modules;
    let profile = match style {
        CockpitStyle::Comanche => return None,
        CockpitStyle::Apache => CustomCockpitProfile {
            layout: crate::cockpit_apache::APACHE_LAYOUT,
            build_plan: crate::cockpit_apache::apache_plan,
        },
        CockpitStyle::Havoc => CustomCockpitProfile {
            layout: cockpit_modules::havoc::HAVOC_LAYOUT,
            build_plan: cockpit_modules::havoc::havoc_plan,
        },
        CockpitStyle::Hind => CustomCockpitProfile {
            layout: cockpit_modules::hind::HIND_LAYOUT,
            build_plan: cockpit_modules::hind::hind_plan,
        },
        CockpitStyle::Tiger => CustomCockpitProfile {
            layout: cockpit_modules::tiger::TIGER_LAYOUT,
            build_plan: cockpit_modules::tiger::tiger_plan,
        },
        CockpitStyle::Rooivalk => CustomCockpitProfile {
            layout: cockpit_modules::rooivalk::ROOIVALK_LAYOUT,
            build_plan: cockpit_modules::rooivalk::rooivalk_plan,
        },
        CockpitStyle::Scobra => CustomCockpitProfile {
            layout: cockpit_modules::scobra::SCOBRA_LAYOUT,
            build_plan: cockpit_modules::scobra::scobra_plan,
        },
        CockpitStyle::Werewolf => CustomCockpitProfile {
            layout: cockpit_modules::werewolf::WEREWOLF_LAYOUT,
            build_plan: cockpit_modules::werewolf::werewolf_plan,
        },
        CockpitStyle::Gazelle => CustomCockpitProfile {
            layout: cockpit_modules::gazelle::GAZELLE_LAYOUT,
            build_plan: cockpit_modules::gazelle::gazelle_plan,
        },
        CockpitStyle::Blackhawk => CustomCockpitProfile {
            layout: cockpit_modules::blackhawk::BLACKHAWK_LAYOUT,
            build_plan: cockpit_modules::blackhawk::blackhawk_plan,
        },
        CockpitStyle::Mi8 => CustomCockpitProfile {
            layout: cockpit_modules::mi8::MI8_LAYOUT,
            build_plan: cockpit_modules::mi8::mi8_plan,
        },
    };
    Some(profile)
}

/// Viewport geometry for one cockpit family. Stock rectangles remain the
/// byte-decoded retail marker scans; procedural families derive their world
/// aperture and both live MFD rectangles from their single layout contract.
pub(crate) fn viewport_rects_for_style(
    style: CockpitStyle,
    width: i32,
    height: i32,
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
    rects.left_panel = scale_design_rect(&layout, layout.left_display, width, height);
    rects.right_panel = scale_design_rect(&layout, layout.right_display, width, height);
    rects
}

/// Whether this cockpit family wants the rotor-instrument page to fill its
/// display rectangle rather than preserve the retail page's internal aspect.
pub(crate) fn rotor_instrument_fill_height(style: CockpitStyle) -> bool {
    custom_profile_for_style(style)
        .map(|profile| profile.layout.rotor_instrument_fill_height)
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
) -> Option<cockpit_light::CockpitPanel> {
    let profile = custom_profile_for_style(style)?;
    let plan = profile.plan();
    let forward_extra_rows = (height + 16) >> 5;
    let packed_height = height + forward_extra_rows;
    let (normal, zones) = crate::cockpit_plan::render_plan(
        &profile.layout,
        &plan,
        width,
        height,
        palette,
        fonts,
    );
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
        let rects = viewport_rects_for_style(CockpitStyle::Apache, 640, 480);
        assert_eq!(rects.forward_world.h, 370);
        assert_eq!((rects.left_panel.x, rects.left_panel.y), (148, 330));
        assert_eq!((rects.left_panel.w, rects.left_panel.h), (124, 122));
        assert_eq!((rects.right_panel.x, rects.right_panel.y), (367, 330));
        assert_eq!((rects.right_panel.w, rects.right_panel.h), (124, 122));
    }

    #[test]
    fn apache_display_slots_scale_together_at_high_resolution() {
        let rects = viewport_rects_for_style(CockpitStyle::Apache, 1900, 1200);
        assert_eq!(rects.forward_world.h, 925);
        assert_eq!((rects.left_panel.x, rects.left_panel.y), (439, 825));
        assert_eq!((rects.left_panel.w, rects.left_panel.h), (369, 305));
        assert_eq!((rects.right_panel.x, rects.right_panel.y), (1089, 825));
        assert_eq!((rects.right_panel.w, rects.right_panel.h), (369, 305));
    }

    #[test]
    fn stock_comanche_layout_is_not_rewritten_by_custom_registry() {
        let stock = mfd::cockpit_viewport_rects(640, 480);
        assert_eq!(viewport_rects_for_style(CockpitStyle::Comanche, 640, 480), stock);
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
        );
        let at = |x: usize, y: usize| normal[y * 640 + x];
        assert_eq!(at(200, 350), 0, "left CRT aperture stays transparent");
        assert_eq!(at(420, 350), 0, "right CRT aperture stays transparent");
        assert_ne!(at(320, 470), 0, "lower center console is opaque");
        assert_ne!(at(150, 100), 0, "sloping left canopy pillar is opaque");
        assert_eq!(at(320, 100), 0, "center windscreen remains open");
        assert_eq!(at(200, 100), 0, "left windscreen remains open");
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
        );
        let rects = viewport_rects_for_style(CockpitStyle::Apache, width as i32, height as i32);
        for rect in [rects.left_panel, rects.right_panel] {
            let x = (rect.x + rect.w / 2) as usize;
            let y = (rect.y + rect.h / 2) as usize;
            assert_eq!(normal[y * width + x], 0, "display center remains transparent");
        }
    }
}
