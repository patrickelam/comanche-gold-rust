//! RAH-66 Comanche (Xtreme) — the oracle's toughest player variant.
//!
//! Same shape as the Buff: the stock airframe with the hull pinned at the
//! PLAYXTRM record's 40 hit points, every other value inherited.

use crate::AircraftSpec;
use cg_core::VehicleProfile;

pub const ID: &str = "xtrm";
pub const DISPLAY_NAME: &str = "RAH-66 Comanche (Xtreme)";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        hull_override: Some(40),
        model_asset: "PLAYXTRM.AI",
        cannon_fire_control_refresh_period: 1,
        ..VehicleProfile::COMANCHE
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    sort_order: Some(2),
    preview_zoom: 100,
    preview_raise: 0,
    profile,
    cockpit: None,
};
