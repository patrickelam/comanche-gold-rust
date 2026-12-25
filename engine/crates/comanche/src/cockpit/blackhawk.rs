//! MH-60L Black Hawk cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the western interior theme
//! until a bespoke Black Hawk panel is designed. To develop this cockpit,
//! replace the `blackhawk_plan` delegation with local composition functions
//! and adjust `BLACKHAWK_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, WESTERN_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const BLACKHAWK_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn blackhawk_plan() -> CockpitPlan {
    generic_plan(&BLACKHAWK_LAYOUT, WESTERN_THEME, "MH-60L BLACK HAWK", 0x60b1_0008)
}
