//! WZ551 wheeled infantry fighting vehicle: fast 6x6 with an autocannon.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "wz551",
    display_name: "WZ551",
    sort_order: 70,
    preview_zoom: 140,
    preview_raise: 8,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[GroundWeaponProfile {
    // 25mm autocannon turret: the WGUN verb's GUN1 tracer family at a
    // conservative 200rpm practical cadence, the wheeled counterpart of
    // the BMP-2's cannon fit.
    slot: WeaponSlot::Cannon,
    discharge: GroundDischargeKind::Gun1,
    gun_class: Some(GroundCannonClass::Medium),
    damage: GroundWeaponDamage::MEDIUM,
    cadence_ticks: 18,
    capacity: 400,
    mounts: &[],
    // 25mm autocannon: ~1100 m/s.
    muzzle_velocity: muzzle_velocity_fps(600),
}];

pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(53);
    GroundVehicleProfile {
        model_asset: "WZ551.AI",
        dead_model_asset: "DEADW551.AI",
        move_verb: "WGUN",
        chassis: GroundChassisKind::Wheeled,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(14) * 3 / 2,
            acceleration: (max_forward_speed / 400).max(1),
            brake_deceleration: (max_forward_speed / 60).max(1),
            coast_deceleration: (max_forward_speed / 180).max(1),
            steering_rate: deg(0.9),
            steering_angle_limit: deg(28.0),
            pivot_steering: false,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            pitch_min: -deg(5.0),
            pitch_max: deg(25.0),
            pitch_min_side: Some(-deg(9.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.85),
            pitch_trim_rate: deg(0.4),
            lock_on_rate: deg(1.2),
            center_rate: deg(1.2),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(8.0),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(40.0),
        max_zoom_x100: 400,
        // Gun-only IFV: the autocannon turret is the whole fixed fit.
        loadout: None,
    }
}
