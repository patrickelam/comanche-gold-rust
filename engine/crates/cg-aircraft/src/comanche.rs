//! RAH-66 Comanche — the oracle airframe.
//!
//! The profile is the stock baseline plus the roster's faster cannon
//! fire-control refresh. The cockpit is the canonical retail panel —
//! byte-exact PCX compositing in the client host, not procedural content —
//! so this module carries no cockpit spec.

use crate::AircraftSpec;
use cg_core::VehicleProfile;

pub const ID: &str = "comanche";
pub const DISPLAY_NAME: &str = "RAH-66 Comanche";

pub fn profile() -> VehicleProfile {
    VehicleProfile {
        cannon_fire_control_refresh_period: 4,
        ..VehicleProfile::COMANCHE
    }
}

pub const SPEC: AircraftSpec = AircraftSpec {
    id: ID,
    display_name: DISPLAY_NAME,
    sort_order: None,
    preview_zoom: 100,
    preview_raise: 0,
    profile,
    cockpit: None,
};
