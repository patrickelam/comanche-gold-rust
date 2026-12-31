//! SA-13 Gopher: tracked IR missile carrier on the MT-LB chassis.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile,
    GroundTurretProfile, GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "sa13",
    display_name: "SA-13 Gopher",
    sort_order: 130,
    preview_zoom: 138,
    preview_raise: 8,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[
    GroundWeaponProfile {
        // 9M37 infrared missiles: the TNK2 verb's GUN3 guided branch. Twin
        // twin-rail pods with reloads inside the hull.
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
    let max_forward_speed = ground_speed_mph(33);
    GroundVehicleProfile {
        model_asset: "SA13.AI",
        dead_model_asset: "DEADTANK.AI",
        move_verb: "TNK2",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(11) * 3 / 2,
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
            pitch_min: -deg(3.0),
            pitch_max: deg(40.0),
            pitch_min_side: Some(-deg(5.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.85),
            pitch_trim_rate: deg(0.4),
            lock_on_rate: deg(1.2),
            center_rate: deg(1.1),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(7.5),
        camera_forward: 0,
        // The twin launcher pods flank the ring pivot at roughly the
        // default eye height, filling the lower corners of the sight.
        // Lifting the eye above the pod roofline drops them low in frame
        // like a barrel should sit.
        camera_eye_lift: Some(feet(6.0)),
        chase_distance: feet(38.0),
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
