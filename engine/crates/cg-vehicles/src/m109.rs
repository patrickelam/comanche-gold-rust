//! M109 self-propelled howitzer: heavy artillery in a direct-fire proof.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundTurretProfile,
    GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "m109",
    display_name: "M109 Howitzer",
    sort_order: 140,
    preview_zoom: 145,
    preview_raise: 10,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[GroundWeaponProfile {
    // M126 155mm howitzer: the TANK verb's GUN2 heavy discharge at the
    // slowest cadence on the roster. Real sustained rate is one round a
    // minute; even compressed for the game rhythm this is a deliberate
    // single-shot hammer with the widest elevation arc in the inventory.
    slot: WeaponSlot::Cannon,
    discharge: GroundDischargeKind::Gun2,
    gun_class: Some(GroundCannonClass::Heavy),
    damage: GroundWeaponDamage::HEAVY,
    cadence_ticks: 150,
    capacity: 100,
    // Empty table: the muzzle chains through the m109a_h3 gun model's
    // authored barrel-tip attachment 15ft ahead of the pivot.
    mounts: &[],
    // 155mm HE at maximum charge: ~680 m/s - a genuine howitzer lob,
    // slow enough that the arc is the weapon.
    muzzle_velocity: muzzle_velocity_fps(600),
}];

pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(30);
    GroundVehicleProfile {
        model_asset: "M109.AI",
        dead_model_asset: "DEADM109.AI",
        move_verb: "TANK",
        chassis: GroundChassisKind::Tracked,
        hull_override: Some(100),
        drive: GroundDriveProfile {
            max_forward_speed,
            max_reverse_speed: ground_speed_mph(9) * 3 / 2,
            acceleration: (max_forward_speed / 700).max(1),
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
            // Artillery piece: -3/+75 real. The wide elevation reach is
            // the vehicle's signature - high-angle arcs over cover.
            pitch_min: -deg(3.0),
            pitch_max: deg(60.0),
            pitch_min_side: Some(-deg(5.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.5),
            pitch_trim_rate: deg(0.35),
            lock_on_rate: deg(0.8),
            center_rate: deg(0.8),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(9.5),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(45.0),
        max_zoom_x100: 400,
        // Artillery piece: the howitzer is the whole fixed fit.
        loadout: None,
    }
}
