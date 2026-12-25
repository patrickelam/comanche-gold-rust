//! Mi-8MTV Hip cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the Soviet turquoise interior
//! theme until a bespoke Hip panel is designed. To develop this cockpit,
//! replace the `mi8_plan` delegation with local composition functions
//! and adjust `MI8_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, SOVIET_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const MI8_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn mi8_plan() -> CockpitPlan {
    generic_plan(&MI8_LAYOUT, SOVIET_THEME, "MI-8MTV HIP", 0x08a1_0009)
}
