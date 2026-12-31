//! 2S6M Tunguska: tracked gun-and-missile air defense system.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile,
    GroundTurretProfile, GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "2s6m",
    display_name: "2S6M Tunguska",
    sort_order: 100,
    preview_zoom: 142,
    preview_raise: 12,
    profile,
};

/// Twin 2A38M muzzle positions in gun space, 16.16 fixed-point feet. The
/// Tunguska carries one cannon on each side of the turret rather than a
/// centerline mount: the tngb_h3 barrel clusters measure at roughly
/// x +/-3.5ft with the muzzles 9.5ft ahead of the elevation pivot. Shots
/// alternate left/right.
const TWIN_MOUNTS: &[[i32; 3]] = &[
    [-222822, -622592, 39321],  // left cannon:  x -3.4ft, fwd 9.5ft, up 0.6ft
    [222822, -622592, 39321],   // right cannon
];

const ARMAMENT: &[GroundWeaponProfile] = &[
    // Twin 2A38M 30mm autocannons: rapid GUN1-family tracer fire,
    // slightly sparser than the Shilka's quad mount.
    GroundWeaponProfile {
        slot: WeaponSlot::Cannon,
        discharge: GroundDischargeKind::Gun1,
        gun_class: Some(GroundCannonClass::Medium),
        damage: GroundWeaponDamage::TRACER,
        cadence_ticks: 3,
        capacity: 1500,
        mounts: TWIN_MOUNTS,
        // 30mm 2A38M: ~960 m/s.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // 9M311 SAMs: the TNK2 verb's GUN3 guided-missile branch. Real
    // fit is eight ready missiles.
    GroundWeaponProfile {
        slot: WeaponSlot::Stingers,
        discharge: GroundDischargeKind::Gun3Guided,
        gun_class: None,
        damage: GroundWeaponDamage::GUIDED_MISSILE,
        cadence_ticks: 60,
        capacity: 16,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // Unguided rocket pods: zero roster capacity - the rails default to
    // the missile fit and rockets exist only when the preflight screen
    // assigns them - but the entry must exist for the slot to be
    // selectable and the discharge resolvable at all.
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
    let max_forward_speed = ground_speed_mph(34);
    GroundVehicleProfile {
        model_asset: "2S6M.AI",
        dead_model_asset: "DEAD2S6M.AI",
        move_verb: "TNK2",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(11) * 3 / 2,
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
            // AA turret: high elevation reach like the Shilka.
            pitch_min: -deg(4.0),
            pitch_max: deg(60.0),
            pitch_min_side: Some(-deg(6.0)),
            // The tngb_h3 gun mesh is authored with its twin barrels dead
            // flat - measured zero slope along both tubes - so no rest
            // compensation. The ZSU is the cranked outlier on the roster.
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.9),
            pitch_trim_rate: deg(0.45),
            lock_on_rate: deg(1.4),
            center_rate: deg(1.3),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(9.0),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(42.0),
        max_zoom_x100: 400,
        // Missile rails on the preflight screen: eight hardpoints,
        // stinger-family only, the 16-round roster default filling every
        // rail at two rounds per slot. The cannons stay a fixed fit.
        loadout: Some(GroundLoadoutProfile {
            hardpoints: 8,
            rockets_allowed: true,
            stingers_allowed: true,
            hellfires_allowed: false,
        }),
    }
}
