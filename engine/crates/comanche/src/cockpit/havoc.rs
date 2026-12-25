//! Mi-28 Havoc cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the Soviet turquoise interior
//! theme until a bespoke Havoc panel is designed. To develop this cockpit,
//! replace the `havoc_plan` delegation with local composition functions
//! and adjust `HAVOC_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, SOVIET_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const HAVOC_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn havoc_plan() -> CockpitPlan {
    generic_plan(&HAVOC_LAYOUT, SOVIET_THEME, "MI-28 HAVOC", 0x28a1_0001)
}
