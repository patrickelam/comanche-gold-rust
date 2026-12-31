//! M35 cargo truck: unarmed utility hauler.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, GroundChassisKind, GroundDriveProfile, GroundScanProfile, GroundVehicleProfile, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "m35a",
    display_name: "M35 Truck",
    sort_order: 150,
    preview_zoom: 135,
    preview_raise: 8,
    profile,
};

/// The stock TRCK verb is unarmed and the assembly carries no weapon
/// parts. Like the HMMWV this is a soft-skin driving proof: slower and
/// heavier than the scout car, and strictly a roster-filler for whatever
/// utility role it ends up serving.
pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(50);
    GroundVehicleProfile {
        model_asset: "M35A.AI",
        dead_model_asset: "DEADM35.AI",
        move_verb: "TRCK",
        chassis: GroundChassisKind::Wheeled,
        hull_override: Some(30),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(12) * 3 / 2,
            acceleration: (max_forward_speed / 450).max(1),
            brake_deceleration: (max_forward_speed / 60).max(1),
            coast_deceleration: (max_forward_speed / 180).max(1),
            steering_rate: deg(0.9),
            steering_angle_limit: deg(28.0),
            pivot_steering: false,
            invert_reverse_steering: true,
        },
        turret: None,
        scan: GroundScanProfile::STANDARD,
        weapons: &[],
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(8.0),
        // M35 cab: the driver sits well forward of the long cargo bed's
        // midpoint, behind the hood at the cab glass.
        camera_forward: feet(7.0),
        // The default half-height lift puts the eye above the cab roof:
        // the driver sits lower, behind the wheel inside the cab.
        camera_eye_lift: Some(feet(2.0)),
        chase_distance: feet(38.0),
        max_zoom_x100: 200,
        // Unarmed utility truck: no hardpoints, no loadout screen fit.
        loadout: None,
    }
}
