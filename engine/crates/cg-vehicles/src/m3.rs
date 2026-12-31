//! M3 Bradley cavalry fighting vehicle: autocannon plus TOW missiles.

use super::{deg, feet, VehicleSpec};
use cg_core::{
    ground_speed_mph, muzzle_velocity_fps, GroundCannonClass, GroundChassisKind, GroundDischargeKind, GroundDriveProfile, GroundLoadoutProfile,
    GroundTurretProfile, GroundScanProfile, GroundVehicleProfile, GroundWeaponDamage, GroundWeaponProfile, WeaponSlot, FIXED_ONE,
};

pub const SPEC: VehicleSpec = VehicleSpec {
    id: "m3",
    display_name: "M3 Bradley",
    sort_order: 60,
    preview_zoom: 140,
    preview_raise: 10,
    profile,
};

const ARMAMENT: &[GroundWeaponProfile] = &[
    // M242 25mm chain gun: 200rpm practical high-rate fire from the
    // GUN1 family.
    GroundWeaponProfile {
        slot: WeaponSlot::Cannon,
        discharge: GroundDischargeKind::Gun1,
        gun_class: Some(GroundCannonClass::Medium),
        damage: GroundWeaponDamage::MEDIUM,
        cadence_ticks: 18,
        capacity: 300,
        mounts: &[],
        // 25mm M791 APDS: ~1100 m/s.
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // BGM-71 TOW: the TNK2 verb's GUN3 guided-missile branch, riding the
    // player's target lock like the BMP-2's Konkurs fit. The 12-round
    // default leaves exactly the two hardpoint slots the Hellfire reserve
    // occupies, filling the eight-slot fit.
    GroundWeaponProfile {
        slot: WeaponSlot::Stingers,
        discharge: GroundDischargeKind::Gun3Guided,
        gun_class: None,
        damage: GroundWeaponDamage::GUIDED_MISSILE,
        cadence_ticks: 56,
        capacity: 12,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
    // Unguided rocket pods: zero roster capacity - the rails default to
    // the TOW fit and rockets exist only when the preflight screen assigns
    // them - but the entry must exist for the slot to be selectable and
    // the discharge resolvable at all.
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
    // Two beam-riding ATGMs in the heavy anti-armor reserve, using the
    // Hellfires ammunition lane only as a HUD/input compatibility label.
    // The round rides the launcher-maintained barrel/designator beam, so
    // the Bradley must keep the sight on target until impact. 100 damage
    // payload per direct hit.
    GroundWeaponProfile {
        slot: WeaponSlot::Hellfires,
        discharge: GroundDischargeKind::Atgm,
        gun_class: None,
        damage: GroundWeaponDamage::ATGM,
        cadence_ticks: 72,
        capacity: 2,
        mounts: &[],
        muzzle_velocity: muzzle_velocity_fps(600),
    },
];

pub fn profile() -> GroundVehicleProfile {
    let max_forward_speed = ground_speed_mph(35);
    GroundVehicleProfile {
        model_asset: "M3.AI",
        dead_model_asset: "DEADM3.AI",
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
            // Bradley mount: the 25mm elevates high for air defense in
            // reality; the TOW rail limits the useful arc, so the proof
            // values sit between the two.
            pitch_min: -deg(5.0),
            pitch_max: deg(30.0),
            pitch_min_side: Some(-deg(9.0)),
            gun_rest_elevation: 0,
            yaw_trim_rate: deg(0.8),
            pitch_trim_rate: deg(0.35),
            lock_on_rate: deg(1.0),
            center_rate: deg(1.0),
        }),
        scan: GroundScanProfile::STANDARD,
        weapons: ARMAMENT,
        collision_damage_scale: FIXED_ONE,
        camera_height: feet(8.5),
        camera_forward: 0,
        camera_eye_lift: None,
        chase_distance: feet(42.0),
        max_zoom_x100: 600,
        // The Bradley is the roster's full-freedom fit: eight hardpoints
        // taking hellfires, rockets, or stingers in any mix. The default
        // is six slots of TOW (12 rounds) plus the two-slot Hellfire
        // reserve.
        loadout: Some(GroundLoadoutProfile {
            hardpoints: 8,
            rockets_allowed: true,
            stingers_allowed: true,
            hellfires_allowed: true,
        }),
    }
}
