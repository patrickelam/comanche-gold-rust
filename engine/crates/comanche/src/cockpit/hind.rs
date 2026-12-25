//! Mi-24 Hind cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the Soviet turquoise interior
//! theme until a bespoke Hind panel is designed. To develop this cockpit,
//! replace the `hind_plan` delegation with local composition functions
//! and adjust `HIND_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, SOVIET_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const HIND_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn hind_plan() -> CockpitPlan {
    generic_plan(&HIND_LAYOUT, SOVIET_THEME, "MI-24 HIND", 0x24a1_0002)
}
