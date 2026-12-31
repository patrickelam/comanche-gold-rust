//! BMP-2 proof vehicle: tracked infantry fighting vehicle with a composite
//! loadout - autocannon plus guided anti-tank missiles.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile,
    GroundTurretProfile, GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "bmp2",
    display_name: "BMP-2",
    sort_order: 20,
    preview_zoom: 140,
    preview_raise: 10,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[
    // 2A42 30mm autocannon: 300rpm practical low-rate fire from the
    // GUN1 family. ~960 m/s.
    GroundWeaponProfile {
        slot: WeaponSlot::Cannon,
        discharge: GroundDischargeKind::Gun1,
        gun_class: Some(GroundCannonClass::Medium),
        damage: GroundWeaponDamage::MEDIUM,
        cadence_ticks: 12,
        capacity: 300,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // 9M113 Konkurs ATGM: the TNK2 verb's GUN3 guided-missile branch (the
    // same constructor family the NPC missile carriers use), riding the
    // player's target lock.
    GroundWeaponProfile {
        slot: WeaponSlot::Stingers,
        discharge: GroundDischargeKind::Gun3Guided,
        gun_class: None,
        damage: GroundWeaponDamage::GUIDED_MISSILE,
        cadence_ticks: 48,
        capacity: 16,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // Unguided rocket pods: the same GUN3 helper's unguided branch. The
    // roster capacity is zero - the rails default to the Konkurs fit, and
    // rockets exist only when the preflight screen assigns them - but the
    // entry must be present or the slot is unselectable and the discharge
    // unresolved no matter how many rockets the screen loads.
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

/// The tracked proof. Composite armament per the player-ground-vehicles
/// spec's loadout note: the TNK2 verb's GUN3 helper is one discharge with
/// a control-bit branch, and the player path selects the branch per
/// weapon entry, so one move verb carries both systems.
pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(30);
    GroundVehicleProfile {
        model_asset: "BMP-2.AI",
        dead_model_asset: "DEADBMP2.AI",
        move_verb: "TNK2",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(12) * 3 / 2,
            acceleration: (max_forward_speed / 600).max(1),
            brake_deceleration: (max_forward_speed * 27 / 64).max(1),
            coast_deceleration: (max_forward_speed / 30).max(1),
            steering_rate: deg(0.18),
            steering_angle_limit: deg(0.45),
            pivot_steering: true,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            pitch_min: -deg(5.0),
            pitch_max: deg(20.0),
            pitch_min_side: Some(-deg(10.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.8),
            pitch_trim_rate: deg(0.35),
            lock_on_rate: deg(1.0),
            center_rate: deg(1.0),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(8.0),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(40.0),
        max_zoom_x100: 600,
        // Konkurs rails on the preflight screen: eight hardpoints,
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
