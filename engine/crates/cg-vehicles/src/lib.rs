//! Player-driveable ground vehicle content: the baked-in roster.
//!
//! One module per vehicle. Each module owns the deterministic sim profile
//! plus presentation metadata, following the `cg-aircraft` roster pattern.
//! The client and dedicated server compile the same tables, so multiplayer
//! profile agreement is a compile-time fact rather than a file-distribution
//! contract.
//!
//! The crate is pure content: no behavior, no I/O, no presentation output.

pub mod bmp2;
pub mod brdm;
pub mod humvee;
pub mod m109;
pub mod m1a2;
pub mod m3;
pub mod m35a;
pub mod sa13;
pub mod sa8;
pub mod sa9;
pub mod t80;
pub mod t90;
pub mod tungs6m;
pub mod wz551;
pub mod zsu;

use cg_core::GroundVehicleProfile;

/// One driveable ground vehicle: everything static the sim, client, and
/// server need to know about it.
#[derive(Clone, Copy)]
pub struct VehicleSpec {
    /// Stable selection key, lowercase - carried in client selection state
    /// and on the multiplayer wire in the existing aircraft-id lane.
    pub id: &'static str,
    /// Menu display label.
    pub display_name: &'static str,
    /// Menu-ordering key within the ground-vehicle group.
    pub sort_order: i32,
    /// Loadout/preview camera distance as a percent of exact fit.
    pub preview_zoom: i64,
    /// Loadout/preview vertical framing shift as a percent of fitted radius.
    pub preview_raise: i64,
    /// Deterministic sim behavior profile.
    pub profile: fn() -> GroundVehicleProfile,
}

/// The ground roster in menu order. These rows are appended after the
/// aircraft roster by the host adapter; no ground row can ever occupy row
/// zero, which remains the oracle Comanche fallback.
pub static ROSTER: &[VehicleSpec] = &[
    brdm::SPEC,
    bmp2::SPEC,
    t80::SPEC,
    t90::SPEC,
    m1a2::SPEC,
    m3::SPEC,
    wz551::SPEC,
    humvee::SPEC,
    zsu::SPEC,
    tungs6m::SPEC,
    sa8::SPEC,
    sa9::SPEC,
    sa13::SPEC,
    m109::SPEC,
    m35a::SPEC,
];

/// Resolve one ground-vehicle id, case-insensitively. Unknown ids return
/// `None` so callers can distinguish aircraft selections from ground ones.
pub fn resolve(id: &str) -> Option<&'static VehicleSpec> {
    ROSTER.iter().find(|spec| spec.id.eq_ignore_ascii_case(id))
}

/// Resolve one id to its deterministic profile.
pub fn resolve_profile(id: &str) -> Option<GroundVehicleProfile> {
    resolve(id).map(|spec| (spec.profile)())
}

/// Every ground roster id in menu order.
pub fn roster_ids() -> Vec<&'static str> {
    ROSTER.iter().map(|spec| spec.id).collect()
}

/// Decimal degrees to oracle full-circle signed angle units.
pub(crate) fn deg(value: f64) -> i32 {
    (value * f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE)).round() as i32
}

/// Feet to oracle object-position units.
pub(crate) fn feet(value: f64) -> i64 {
    (value * cg_mission::position_units_for_feet(1) as f64).round() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roster_ids_resolve_case_insensitively() {
        for id in roster_ids() {
            assert!(resolve(id).is_some(), "roster id {id} must resolve");
            assert!(resolve(&id.to_ascii_uppercase()).is_some());
        }
        assert!(resolve("not-a-ground-vehicle").is_none());
    }

    #[test]
    fn proof_roster_facts_are_pinned() {
        let brdm = resolve_profile("brdm").unwrap();
        assert_eq!(brdm.model_asset, "BRDM.AI");
        assert_eq!(brdm.dead_model_asset, "DEADBRDM.AI");
        assert_eq!(brdm.move_verb, "WGUN");
        assert_eq!(brdm.hull_override, Some(60));
        assert_eq!(brdm.chassis, cg_core::GroundChassisKind::Wheeled);
        assert_eq!(brdm.weapons.len(), 1);
        assert_eq!(brdm.weapons[0].slot, cg_core::WeaponSlot::Cannon);
        assert!(brdm.turret.is_some());
        // Loadout-fit pin: the gun-only scout car stays fixed-table while
        // the missile carriers expose their rails on the preflight screen.
        assert!(brdm.loadout.is_none());
        assert!(resolve_profile("m1a2").unwrap().loadout.is_none());
        let bmp2_fit = resolve_profile("bmp2").unwrap().loadout.expect("bmp2 carries a rail fit");
        assert_eq!(bmp2_fit.hardpoints, 8);
        assert!(bmp2_fit.rockets_allowed && bmp2_fit.stingers_allowed);
        assert!(!bmp2_fit.hellfires_allowed);
        // The Bradley is the roster's full-freedom fit - hellfires
        // included at the one-round-per-slot quantum.
        let m3_fit = resolve_profile("m3").unwrap().loadout.expect("m3 carries a hardpoint fit");
        assert!(m3_fit.hellfires_allowed);

        let bmp2 = resolve_profile("bmp2").unwrap();
        assert_eq!(bmp2.model_asset, "BMP-2.AI");
        assert_eq!(bmp2.dead_model_asset, "DEADBMP2.AI");
        assert_eq!(bmp2.move_verb, "TNK2");
        assert_eq!(bmp2.hull_override, Some(100));
        assert_eq!(bmp2.weapons.len(), 3);
        assert_eq!(bmp2.weapons[0].slot, cg_core::WeaponSlot::Cannon);
        assert_eq!(bmp2.weapons[0].discharge, cg_core::GroundDischargeKind::Gun1);
        assert_eq!(bmp2.weapons[1].slot, cg_core::WeaponSlot::Stingers);
        assert_eq!(bmp2.weapons[1].discharge, cg_core::GroundDischargeKind::Gun3Guided);
        assert_eq!(bmp2.chassis, cg_core::GroundChassisKind::Tracked);
        assert!(bmp2.turret.is_some());
    }

    #[test]
    fn every_loadout_family_has_a_weapon_entry() {
        // Structural invariant: a family the loadout screen can assign
        // must carry a weapon-table entry even at zero roster capacity.
        // Without the entry the slot is unselectable in the cycle and the
        // discharge unresolvable no matter how many rounds the screen
        // loads - the entry is what makes the lane a real weapon.
        for spec in ROSTER {
            let profile = (spec.profile)();
            let Some(loadout) = profile.loadout else { continue };
            for (allowed, slot) in [
                (loadout.rockets_allowed, cg_core::WeaponSlot::Rockets),
                (loadout.stingers_allowed, cg_core::WeaponSlot::Stingers),
                (loadout.hellfires_allowed, cg_core::WeaponSlot::Hellfires),
            ] {
                if allowed {
                    assert!(
                        profile.weapons.iter().any(|entry| entry.slot == slot),
                        "{} allows {slot:?} in its loadout but carries no weapon entry for it",
                        spec.id,
                    );
                }
            }
        }
    }

    #[test]
    fn scan_and_weapon_damage_abstractions_are_valid() {
        let ninety_degrees = cg_mission::oracle_angle_degrees(90) as i32;
        for spec in ROSTER {
            let profile = (spec.profile)();
            assert_eq!(
                profile.scan,
                cg_core::GroundScanProfile::STANDARD,
                "{} starts from the stock-equivalent scan envelope",
                spec.id,
            );
            assert!(profile.scan.sensor_range_scale > 0, "{} scan range scale", spec.id);
            for angle in [
                profile.scan.circular_half_angle,
                profile.scan.acquisition_half_angle,
                profile.scan.vertical_half_angle,
            ] {
                assert!((0..=ninety_degrees).contains(&angle), "{} scan angle domain", spec.id);
            }
            for weapon in profile.weapons {
                assert!(weapon.damage.ground >= 0, "{} {:?} ground damage", spec.id, weapon.slot);
                assert!(weapon.damage.air >= 0, "{} {:?} air damage", spec.id, weapon.slot);
                assert!(weapon.capacity >= 0, "{} {:?} capacity", spec.id, weapon.slot);
            }
        }

        let m3 = resolve_profile("m3").unwrap();
        assert!(
            m3.weapons.iter().any(|weapon| {
                weapon.slot == cg_core::WeaponSlot::Hellfires
                    && weapon.discharge == cg_core::GroundDischargeKind::Atgm
                    && weapon.damage == cg_core::GroundWeaponDamage::ATGM
            }),
            "the Bradley's heavy guided anti-armor lane is the beam-riding ATGM abstraction"
        );
        for tank in ["t80", "t90", "m1a2"] {
            let profile = resolve_profile(tank).unwrap();
            assert!(
                profile.weapons.iter().any(|weapon| weapon.slot == cg_core::WeaponSlot::Coax),
                "{tank} keeps coax presence as explicit weapon-table data"
            );
        }
    }

    #[test]
    fn gun_class_balance_baselines_are_pinned() {
        let brdm = resolve_profile("brdm").unwrap();
        assert_eq!(brdm.weapons[0].damage, cg_core::GroundWeaponDamage::LIGHT_MEDIUM);
        assert_eq!(brdm.weapons[0].cadence_ticks, 24, "150rpm practical KPVT cadence");

        for (id, cadence) in [("bmp2", 12), ("m3", 18), ("wz551", 18)] {
            let profile = resolve_profile(id).unwrap();
            let cannon = profile
                .weapons
                .iter()
                .find(|weapon| weapon.slot == cg_core::WeaponSlot::Cannon)
                .unwrap();
            assert_eq!(cannon.gun_class, Some(cg_core::GroundCannonClass::Medium), "{id} cannon class");
            assert_eq!(cannon.damage, cg_core::GroundWeaponDamage::MEDIUM, "{id} medium damage");
            assert_eq!(cannon.cadence_ticks, cadence, "{id} practical flat cadence");
        }

        for tank in ["t80", "t90", "m1a2"] {
            let profile = resolve_profile(tank).unwrap();
            let coax = profile
                .weapons
                .iter()
                .find(|weapon| weapon.slot == cg_core::WeaponSlot::Coax)
                .unwrap();
            assert_eq!(coax.gun_class, Some(cg_core::GroundCannonClass::Light), "{tank} coax class");
            assert_eq!(coax.damage, cg_core::GroundWeaponDamage::LIGHT, "{tank} weak coax damage");
            assert_eq!(coax.cadence_ticks, 5, "{tank} 720rpm cyclic coax cadence");
        }
    }

    #[test]
    fn hull_and_reverse_speed_baselines_are_pinned() {
        for (id, hull, reverse_mph) in [
            ("brdm", 60, 15),
            ("bmp2", 100, 12),
            ("t80", 160, 7),
            ("t90", 180, 6),
            ("m1a2", 180, 15),
            ("m3", 100, 12),
            ("wz551", 100, 14),
            ("humvee", 30, 18),
            ("zsu", 100, 10),
            ("2s6m", 100, 11),
            ("sa8", 100, 13),
            ("sa9", 100, 15),
            ("sa13", 100, 11),
            ("m109", 100, 9),
            ("m35a", 30, 12),
        ] {
            let profile = resolve_profile(id).unwrap();
            assert_eq!(profile.hull_override, Some(hull as i32), "{id} player hull");
            assert_eq!(
                profile.drive.max_reverse_speed,
                cg_core::ground_speed_mph(reverse_mph as i64) * 3 / 2,
                "{id} reverse speed is fifty percent above its {reverse_mph}mph baseline"
            );
        }
    }

    #[test]
    fn tracked_braking_baselines_are_pinned() {
        for (id, numerator, denominator) in [
            ("bmp2", 27, 64),
            ("m3", 27, 64),
            ("m1a2", 27, 80),
            ("zsu", 27, 64),
            ("t80", 27, 80),
            ("t90", 27, 80),
            ("m109", 27, 80),
            ("2s6m", 27, 64),
            ("sa13", 27, 64),
        ] {
            let profile = resolve_profile(id).unwrap();
            assert_eq!(profile.chassis, cg_core::GroundChassisKind::Tracked, "{id} chassis");
            assert_eq!(
                profile.drive.brake_deceleration,
                (profile.drive.max_forward_speed * numerator / denominator).max(1),
                "{id} tracked braking force"
            );
            assert_eq!(
                profile.drive.coast_deceleration,
                (profile.drive.max_forward_speed / 30).max(1),
                "{id} tracked coasting force"
            );
        }
    }

    #[test]
    fn every_roster_vehicle_has_valid_drive_data() {
        for spec in ROSTER {
            let profile = (spec.profile)();
            assert!(!profile.model_asset.is_empty(), "{} model asset", spec.id);
            assert!(!profile.dead_model_asset.is_empty(), "{} dead asset", spec.id);
            assert!(profile.drive.max_forward_speed > 0, "{} forward speed", spec.id);
            assert!(profile.drive.max_reverse_speed > 0, "{} reverse speed", spec.id);
            assert!(profile.drive.acceleration > 0, "{} acceleration", spec.id);
            assert!(profile.drive.brake_deceleration > profile.drive.acceleration, "{} braking", spec.id);
            assert!(profile.drive.steering_rate > 0, "{} steering rate", spec.id);
        }
    }
}
