//! Ka-50 Werewolf cockpit profile - placeholder composition.
//!
//! Shares the generic placeholder layout and the Soviet turquoise interior
//! theme until a bespoke Werewolf panel is designed. To develop this
//! cockpit, replace the `werewolf_plan` delegation with local composition
//! functions and adjust `WEREWOLF_LAYOUT` to the real panel geometry.

use super::generic::{generic_plan, PLACEHOLDER_LAYOUT, SOVIET_THEME};
use super::plan::{CockpitLayout, CockpitPlan};

pub(crate) const WEREWOLF_LAYOUT: CockpitLayout = PLACEHOLDER_LAYOUT;

pub(crate) fn werewolf_plan() -> CockpitPlan {
    generic_plan(&WEREWOLF_LAYOUT, SOVIET_THEME, "KA-50 WEREWOLF", 0x50a1_0006)
}
