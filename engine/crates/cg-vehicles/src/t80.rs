//! T-80 main battle tank: heavy tracked armor with a 125mm smoothbore gun.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "t80",
    display_name: "T-80",
    sort_order: 30,
    preview_zoom: 145,
    preview_raise: 10,
    profile,
};

/// PKT coaxial machine gun muzzle in gun space, 16.16 fixed-point feet.
/// The coax barrel ends at the mantlet beside the main gun rather than at
/// the 20ft barrel tip: a shallow forward offset with the lateral spacing
/// of the real side-by-side mount.
const COAX_MOUNT: &[[i32; 3]] = &[
    [52429, -458752, 0],  // x +0.8ft, fwd 7.0ft, pivot height
];

const ARMAMENT: &[GroundWeaponProfile] = &[
    GroundWeaponProfile {
        // 2A46 125mm smoothbore: the TANK verb's GUN2 heavy direct-fire
        // discharge, slow-firing and hard-hitting. Real sustained rate is
        // 6-8 rounds per minute; the game cadence compresses that to a
        // useful but deliberate heavy-gun rhythm.
        slot: WeaponSlot::Cannon,
        discharge: GroundDischargeKind::Gun2,
        gun_class: Some(GroundCannonClass::Heavy),
        damage: GroundWeaponDamage::HEAVY,
        cadence_ticks: 90,
        capacity: 100,
        // Empty table: the muzzle chains through the t80a_h3 gun model's
        // authored barrel-tip attachment.
        mounts: &[],
        // 125mm APFSDS: ~1700 m/s, effectively flat at battle ranges.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    GroundWeaponProfile {
        // PKT 7.62mm coaxial machine gun: rapid GUN1-family tracer fire
        // on the dedicated coax ammunition lane. Real coax load is
        // ~2000 rounds.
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
    let max_forward_speed = ground_speed_mph(37);
    GroundVehicleProfile {
        model_asset: "T80.AI",
        dead_model_asset: "DEADT80.AI",
        move_verb: "TANK",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(160),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(7) * 3 / 2,
            acceleration: (max_forward_speed / 650).max(1),
            brake_deceleration: (max_forward_speed * 27 / 80).max(1),
            coast_deceleration: (max_forward_speed / 30).max(1),
            steering_rate: deg(0.15),
            steering_angle_limit: deg(0.38),
            pivot_steering: true,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            // 2A46 mount: -6/+14 real, with the forward deck limiting
            // depression and the flanks clearing a little lower.
            pitch_min: -deg(5.0),
            pitch_max: deg(14.0),
            pitch_min_side: Some(-deg(7.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.6),
            pitch_trim_rate: deg(0.3),
            lock_on_rate: deg(0.9),
            center_rate: deg(0.9),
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
