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
        assert_eq!(brdm.hull_override, Some(30));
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
        assert_eq!(bmp2.hull_override, Some(50));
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
