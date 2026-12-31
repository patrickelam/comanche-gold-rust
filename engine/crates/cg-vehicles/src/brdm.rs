//! BRDM-2 proof vehicle: wheeled, lightly armed scout car.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "brdm",
    display_name: "BRDM-2",
    sort_order: 10,
    preview_zoom: 135,
    preview_raise: 8,
    profile,
};

const TURRET_GUN: &[GroundWeaponProfile] = &[GroundWeaponProfile {
    slot: WeaponSlot::Cannon,
    discharge: GroundDischargeKind::Gun1,
    gun_class: Some(GroundCannonClass::Light),
    damage: GroundWeaponDamage::LIGHT_MEDIUM,
    cadence_ticks: 24,
    capacity: 500,
    mounts: &[],
    // 14.5mm KPVT heavy machine gun: ~1000 m/s.
    muzzle_velocity: muzzle_velocity_fps(600),
}];

/// The wheeled proof. Its small turret gun reuses the oracle GUN1 tracer
/// discharge family through the WGUN verb; the wheeled chassis isolates
/// steering-angle drive feel from the tracked pivot model.
pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(50);
    GroundVehicleProfile {
        model_asset: "BRDM.AI",
        dead_model_asset: "DEADBRDM.AI",
        move_verb: "WGUN",
        chassis: GroundChassisKind::Wheeled,
        hull_override: Some(60),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(15) * 3 / 2,
            acceleration: (max_forward_speed / 380).max(1),
            brake_deceleration: (max_forward_speed / 60).max(1),
            coast_deceleration: (max_forward_speed / 180).max(1),
            steering_rate: deg(1.0),
            steering_angle_limit: deg(30.0),
            pivot_steering: false,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            pitch_min: -deg(7.0),
            pitch_max: deg(30.0),
            pitch_min_side: Some(-deg(14.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.9),
            pitch_trim_rate: deg(0.4),
            lock_on_rate: deg(1.4),
            center_rate: deg(1.4),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: TURRET_GUN,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(7.0),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(35.0),
        max_zoom_x100: 400,
        // Gun-only scout car: the KPVT turret is the whole fixed fit.
        loadout: None,
    }
}
