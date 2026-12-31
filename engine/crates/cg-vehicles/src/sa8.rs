//! SA-8 Gecko: wheeled amphibious surface-to-air missile carrier.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile,
    GroundTurretProfile, GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "sa8",
    display_name: "SA-8 Gecko",
    sort_order: 110,
    preview_zoom: 140,
    preview_raise: 10,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[
    GroundWeaponProfile {
        // 9M33 missiles: the WMSL verb's guided branch. Six ready rounds on
        // the real rotating launcher.
        slot: WeaponSlot::Stingers,
        discharge: GroundDischargeKind::Gun3Guided,
        gun_class: None,
        damage: GroundWeaponDamage::GUIDED_MISSILE,
        cadence_ticks: 64,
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
    let max_forward_speed = ground_speed_mph(50);
    GroundVehicleProfile {
        model_asset: "SA8.AI",
        dead_model_asset: "DEADW551.AI",
        move_verb: "WMSL",
        chassis: GroundChassisKind::Wheeled,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(13) * 3 / 2,
            acceleration: (max_forward_speed / 400).max(1),
            brake_deceleration: (max_forward_speed / 58).max(1),
            coast_deceleration: (max_forward_speed / 180).max(1),
            steering_rate: deg(0.85),
            steering_angle_limit: deg(26.0),
            pivot_steering: false,
            invert_reverse_steering: true,
        },
        turret: Some(GroundTurretProfile {
            yaw_min: None,
            yaw_max: None,
            // The launcher rail elevates for high-angle shots; depression
            // barely exists over the cab-forward hull.
            pitch_min: -deg(2.0),
            pitch_max: deg(45.0),
            pitch_min_side: Some(-deg(4.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.8),
            pitch_trim_rate: deg(0.4),
            lock_on_rate: deg(1.2),
            center_rate: deg(1.1),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(8.5),
        camera_forward: 0,
        // The radar head rises feet above the turret ring dead ahead of
        // the ring pivot: the default half-height lift leaves it filling
        // the centre of the gunner sight. Lift the eye well above the
        // roofline clutter so the sight line clears the antenna.
        camera_eye_lift: Some(feet(8.0)),
        chase_distance: feet(40.0),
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
