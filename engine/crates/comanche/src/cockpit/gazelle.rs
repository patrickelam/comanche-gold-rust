//! SA-342 Gazelle cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the western interior theme
//! until a bespoke Gazelle panel is designed. To develop this cockpit,
//! replace the `gazelle_plan` delegation with local composition functions
//! and adjust `GAZELLE_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, WESTERN_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const GAZELLE_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn gazelle_plan() -> CockpitPlan {
    generic_plan(&GAZELLE_LAYOUT, WESTERN_THEME, "SA-342 GAZELLE", 0x42a1_0007)
}
