//! HMMWV scout truck: unarmed, fastest vehicle on the roster.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, GroundChassisKind, GroundDriveProfile, GroundScanProfile, GroundVehicleProfile, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "humvee",
    display_name: "HMMWV",
    sort_order: 80,
    preview_zoom: 130,
    preview_raise: 6,
    profile,
};

/// The stock TRCK verb is unarmed and the assembly carries no turret
/// parts, so the proof fit honors the asset: the HMMWV is the roster's
/// pure runabout - thin-skinned but far quicker than anything armored.
/// Armament is a tuning question for later (a ring-mounted .50 cal would
/// be a GUN1 entry here) rather than a fabrication now.
pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(65);
    GroundVehicleProfile {
        model_asset: "HUMVEE.AI",
        dead_model_asset: "DEADHUM.AI",
        move_verb: "TRCK",
        chassis: GroundChassisKind::Wheeled,
        hull_override: Some(30),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(18) * 3 / 2,
            acceleration: (max_forward_speed / 340).max(1),
            brake_deceleration: (max_forward_speed / 55).max(1),
            coast_deceleration: (max_forward_speed / 180).max(1),
            steering_rate: deg(1.2),
            steering_angle_limit: deg(32.0),
            pivot_steering: false,
            invert_reverse_steering: true,
        },
        turret: None,
        scan: GroundScanProfile::STANDARD,
        weapons: &[],
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(6.5),
        // HMMWV windshield: the driver eye sits a couple of feet forward
        // of the hull centre at the base of the cab glass.
        camera_forward: feet(2.0),
        camera_eye_lift: None,
        chase_distance: feet(32.0),
        max_zoom_x100: 200,
        // Turretless runabout: the player fire-control chain is
        // turret-slaved, so hardpoints stay off until that is answered.
        loadout: None,
    }
}
