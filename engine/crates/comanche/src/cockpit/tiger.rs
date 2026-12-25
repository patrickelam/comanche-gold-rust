//! Eurocopter Tiger cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the western interior theme
//! until a bespoke Tiger panel is designed. To develop this cockpit,
//! replace the `tiger_plan` delegation with local composition functions
//! and adjust `TIGER_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, WESTERN_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const TIGER_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn tiger_plan() -> CockpitPlan {
    generic_plan(&TIGER_LAYOUT, WESTERN_THEME, "EC-665 TIGER", 0x71a1_0003)
}
