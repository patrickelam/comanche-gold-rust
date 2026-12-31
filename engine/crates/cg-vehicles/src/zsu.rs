//! ZSU-23-4 Shilka: quad 23mm self-propelled anti-aircraft gun.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "zsu",
    display_name: "ZSU-23-4",
    sort_order: 90,
    preview_zoom: 140,
    preview_raise: 10,
    profile,
};

/// Quad AZP-23 muzzle positions in gun space, 16.16 fixed-point feet. The
/// real mount carries the four guns on two cradles - two side by side up
/// top, two side by side below - so the table is a 2x2 grid of barrel
/// tips roughly 10.5ft ahead of the elevation pivot, measured against the
/// zsug_h3 barrel-cluster geometry. Shots alternate through all four.
const QUAD_MOUNTS: &[[i32; 3]] = &[
    [-85197, -688128, 222822],  // left lower:  x -1.3ft, fwd 10.5ft, up 3.4ft
    [85197, -688128, 222822],   // right lower
    [-85197, -688128, 327680],  // left upper:  up 5.0ft
    [85197, -688128, 327680],   // right upper
];

const ARMAMENT: &[GroundWeaponProfile] = &[GroundWeaponProfile {
    // Four AZP-23 23mm autocannons: the TGUN verb's GUN1 tracer family at
    // the fastest cadence on the roster. Real combined rate of fire is
    // thousands of rounds per minute; cadence 2 at the 60Hz tick is the
    // densest the tracer family sustains.
    slot: WeaponSlot::Cannon,
    discharge: GroundDischargeKind::Gun1,
    gun_class: Some(GroundCannonClass::Medium),
    damage: GroundWeaponDamage::TRACER,
    cadence_ticks: 2,
    capacity: 2000,
    mounts: QUAD_MOUNTS,
    // 23mm AZP-23: ~970 m/s.
    muzzle_velocity: muzzle_velocity_fps(600),
}];

pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(24);
    GroundVehicleProfile {
        model_asset: "ZSU.AI",
        dead_model_asset: "DEADTANK.AI",
        move_verb: "TGUN",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(10) * 3 / 2,
            acceleration: (max_forward_speed / 600).max(1),
            brake_deceleration: (max_forward_speed * 27 / 64).max(1),
            coast_deceleration: (max_forward_speed / 30).max(1),
            steering_rate: deg(0.17),
            steering_angle_limit: deg(0.42),
            pivot_steering: true,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            // The AA mount elevates nearly vertical in reality (-4/+85);
            // the proof arc keeps most of that skyward reach.
            pitch_min: -deg(4.0),
            pitch_max: deg(60.0),
            pitch_min_side: Some(-deg(7.0)),
            // The zsug_h3 mesh authors its four barrels cranked in the AA
            // ready position: playtest calibration puts the visual rest
            // angle at +25 degrees. Physical barrel travel stays -4/+60,
            // so the joint lane works -29/+35 to keep the bolts glued to
            // the barrels - the mount can still depress onto the horizon.
            gun_rest_elevation: deg(25.0),
            yaw_trim_rate: deg(1.0),
            pitch_trim_rate: deg(0.5),
            lock_on_rate: deg(1.5),
            center_rate: deg(1.4),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(8.5),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(40.0),
        max_zoom_x100: 400,
        // Pure gun-truck: the quad cannon fit is fixed, no hardpoints.
        loadout: None,
    }
}
