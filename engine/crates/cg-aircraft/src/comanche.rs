//! RAH-66 Comanche — the oracle airframe.
//!
//! The profile is the stock baseline verbatim: every multiplier exactly 1.0
//! and every constant the hardcoded value the oracle's integrator carried.
//! The cockpit is the canonical retail panel — byte-exact PCX compositing in
//! the client host, not procedural content — so this module carries no
//! cockpit spec.

use crate::AircraftSpec;
use cg_core::VehicleProfile;

pub const ID: &str = "comanche";
pub const DISPLAY_NAME: &str = "RAH-66 Comanche";

pub fn profile() -> VehicleProfile {
    VehicleProfile::COMANCHE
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
