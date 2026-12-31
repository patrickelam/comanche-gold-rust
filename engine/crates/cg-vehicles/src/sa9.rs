//! SA-9 Gaskin: light wheeled IR missile carrier on the BRDM chassis.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile,
    GroundTurretProfile, GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "sa9",
    display_name: "SA-9 Gaskin",
    sort_order: 120,
    preview_zoom: 138,
    preview_raise: 8,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[
    GroundWeaponProfile {
        // 9M31 infrared missiles: the WMSL verb's guided branch. Four rails
        // ready plus stowed reloads; the proof capacity carries the reloads.
        slot: WeaponSlot::Stingers,
        discharge: GroundDischargeKind::Gun3Guided,
        gun_class: None,
        damage: GroundWeaponDamage::GUIDED_MISSILE,
        cadence_ticks: 56,
        capacity: 16,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // Unguided rocket pods: zero roster capacity - present so the slot is
    // selectable and the discharge resolvable when the preflight screen
    // assigns rockets to the rails.
    GroundWeaponProfile {
        slot: WeaponSlot::Rockets,
        discharge: GroundDischargeKind::Gun3,
        gun_class: None,
        damage: GroundWeaponDamage::ROCKET,
        cadence_ticks: 16,
        capacity: 0,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
];

pub fn profile() -> GroundVehicleProfile {
    // Built on the BRDM-2 chassis, so it is the quickest missile carrier
    // on the roster - shoot-and-scoot is its whole doctrine.
    let max_forward_speed = ground_speed_mph(55);
    GroundVehicleProfile {
        model_asset: "SA9.AI",
        dead_model_asset: "DEADSA9.AI",
        move_verb: "WMSL",
        chassis: GroundChassisKind::Wheeled,
        hull_override: Some(100),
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
            pitch_min: -deg(3.0),
            pitch_max: deg(40.0),
            pitch_min_side: Some(-deg(5.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.9),
            pitch_trim_rate: deg(0.4),
            lock_on_rate: deg(1.3),
            center_rate: deg(1.2),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(7.5),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(37.0),
        max_zoom_x100: 400,
        // Missile rails on the preflight screen: eight hardpoints,
        // stinger-family only, the 16-round roster default filling every
        // rail at two rounds per slot.
        loadout: Some(GroundLoadoutProfile {
            hardpoints: 8,
            rockets_allowed: true,
            stingers_allowed: true,
            hellfires_allowed: false,
        }),
    }
}
