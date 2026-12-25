//! Denel Rooivalk cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the western interior theme
//! until a bespoke Rooivalk panel is designed. To develop this cockpit,
//! replace the `rooivalk_plan` delegation with local composition functions
//! and adjust `ROOIVALK_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, WESTERN_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const ROOIVALK_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn rooivalk_plan() -> CockpitPlan {
    generic_plan(&ROOIVALK_LAYOUT, WESTERN_THEME, "ROOIVALK", 0x60a1_0004)
}
