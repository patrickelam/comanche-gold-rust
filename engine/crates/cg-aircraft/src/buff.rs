//! RAH-66 Comanche (Buff) — the oracle's mid-hull player variant.
//!
//! The retail game ships three player .AI records differing only in hit
//! points (PLAYER 20, PLAYBUFF 30, PLAYXTRM 40); missions pick one for the
//! type-list slot. As a profile this is a pure copy of the stock airframe
//! with the hull pinned — every other value inherits the baseline,
//! including the COMA attachment geometry. The cockpit is the canonical
//! retail panel like the stock airframe.

use crate::AircraftSpec;
use cg_core::VehicleProfile;

pub const ID: &str = "buff";
pub const DISPLAY_NAME: &str = "RAH-66 Comanche (Buff)";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        hull_override: Some(30),
        model_asset: "PLAYBUFF.AI",
        cannon_fire_control_refresh_period: 4,
        ..VehicleProfile::COMANCHE
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    // Group the Comanche family at the top of the selection list.
    sort_order: Some(1),
    preview_zoom: 100,
    preview_raise: 0,
    profile,
    cockpit: None,
};
