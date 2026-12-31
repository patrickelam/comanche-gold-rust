//! M1A2 Abrams main battle tank: fast, heavily armored NATO counterweight.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "m1a2",
    display_name: "M1A2 Abrams",
    sort_order: 50,
    preview_zoom: 148,
    preview_raise: 10,
    profile,
};

/// M240 coaxial machine gun muzzle in gun space, 16.16 fixed-point feet.
/// The Abrams coax sits beside the main gun at the mantlet, mirrored to
/// the opposite side from the Soviet PKT layout.
const COAX_MOUNT: &[[i32; 3]] = &[
    [-52429, -458752, 0],  // x -0.8ft, fwd 7.0ft, pivot height
];

const ARMAMENT: &[GroundWeaponProfile] = &[
    GroundWeaponProfile {
        // M256 120mm smoothbore: TANK-verb heavy discharge. The Abrams is
        // manually loaded, so its cadence runs a touch slower than the
        // autoloaded Soviet guns but hits in the same heavy family.
        slot: WeaponSlot::Cannon,
        discharge: GroundDischargeKind::Gun2,
        gun_class: Some(GroundCannonClass::Heavy),
        damage: GroundWeaponDamage::HEAVY,
        cadence_ticks: 84,
        capacity: 100,
        mounts: &[],
        // 120mm APFSDS: ~1700 m/s, effectively flat at battle ranges.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    GroundWeaponProfile {
        // M240 7.62mm coaxial machine gun on the dedicated coax lane.
        // Real coax load is over 10,000 rounds; 2400 reads generous but
        // finite on the HUD.
        slot: WeaponSlot::Coax,
        discharge: GroundDischargeKind::Gun1,
        gun_class: Some(GroundCannonClass::Light),
        damage: GroundWeaponDamage::LIGHT,
        cadence_ticks: 5,
        capacity: 2400,
        mounts: COAX_MOUNT,
        // 7.62mm ball: ~850 m/s.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
];

pub fn profile() -> GroundVehicleProfile {
    // The gas turbine is the Abrams' signature: top speed matches the
    // Soviet tanks but it spools up far quicker.
    let max_forward_speed = ground_speed_mph(36);
    GroundVehicleProfile {
        model_asset: "M1A2.AI",
        dead_model_asset: "DEADTANK.AI",
        move_verb: "TANK",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(180),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(15) * 3 / 2,
            acceleration: (max_forward_speed / 550).max(1),
            brake_deceleration: (max_forward_speed * 27 / 80).max(1),
            coast_deceleration: (max_forward_speed / 30).max(1),
            steering_rate: deg(0.17),
            steering_angle_limit: deg(0.42),
            pivot_steering: true,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            // M1 mount: -10/+20 real, the best depression of the tank
            // group; the forward hull still masks the lowest angles.
            pitch_min: -deg(6.0),
            pitch_max: deg(20.0),
            pitch_min_side: Some(-deg(10.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.7),
            pitch_trim_rate: deg(0.35),
            lock_on_rate: deg(1.1),
            center_rate: deg(1.0),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE / 2,
        camera_height: feet(9.5),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(46.0),
        max_zoom_x100: 800,
        // Gun platform: no assignable hardpoints, the main gun and coax
        // are the whole fixed fit.
        loadout: None,
    }
}
