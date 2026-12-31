//! T-90 main battle tank: the heaviest armor on the roster.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "t90",
    display_name: "T-90",
    sort_order: 40,
    preview_zoom: 145,
    preview_raise: 10,
    profile,
};

/// PKT coaxial machine gun muzzle in gun space, 16.16 fixed-point feet:
/// mantlet-height beside the main gun, matching the T-80 layout.
const COAX_MOUNT: &[[i32; 3]] = &[
    [52429, -458752, 0],  // x +0.8ft, fwd 7.0ft, pivot height
];

const ARMAMENT: &[GroundWeaponProfile] = &[
    GroundWeaponProfile {
        // 2A46M 125mm smoothbore: same TANK-verb heavy discharge family as
        // the T-80, marginally faster to reflect the newer autoloader.
        slot: WeaponSlot::Cannon,
        discharge: GroundDischargeKind::Gun2,
        gun_class: Some(GroundCannonClass::Heavy),
        damage: GroundWeaponDamage::HEAVY,
        cadence_ticks: 80,
        capacity: 100,
        mounts: &[],
        // 125mm APFSDS: ~1700 m/s, effectively flat at battle ranges.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    GroundWeaponProfile {
        // PKT 7.62mm coaxial machine gun on the dedicated coax lane.
        slot: WeaponSlot::Coax,
        discharge: GroundDischargeKind::Gun1,
        gun_class: Some(GroundCannonClass::Light),
        damage: GroundWeaponDamage::LIGHT,
        cadence_ticks: 5,
        capacity: 2000,
        mounts: COAX_MOUNT,
        // 7.62mm ball: ~850 m/s.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
];

pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(32);
    GroundVehicleProfile {
        model_asset: "T90.AI",
        dead_model_asset: "DEADTANK.AI",
        move_verb: "TANK",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(180),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(6) * 3 / 2,
            acceleration: (max_forward_speed / 700).max(1),
            brake_deceleration: (max_forward_speed * 27 / 80).max(1),
            coast_deceleration: (max_forward_speed / 30).max(1),
            steering_rate: deg(0.14),
            steering_angle_limit: deg(0.35),
            pivot_steering: true,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            pitch_min: -deg(5.0),
            pitch_max: deg(14.0),
            pitch_min_side: Some(-deg(7.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.55),
            pitch_trim_rate: deg(0.3),
            lock_on_rate: deg(0.85),
            center_rate: deg(0.85),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE / 2,
        camera_height: feet(9.0),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(45.0),
        max_zoom_x100: 800,
        // Gun platform: no assignable hardpoints, the main gun and coax
        // are the whole fixed fit.
        loadout: None,
    }
}
