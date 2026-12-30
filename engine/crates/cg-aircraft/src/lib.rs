//! Flyable aircraft content: the baked-in roster.
//!
//! One module per helicopter. Each module owns everything static about its
//! airframe: the sim profile (a typed deviation literal over the Comanche's
//! oracle-stock baseline), presentation metadata (display name, menu order,
//! loadout-render framing), and the procedural cockpit composition for
//! airframes that carry one.
//!
//! This crate is the single source of truth every consumer resolves through:
//! the single-player client, the multiplayer client, and the dedicated
//! server all share the exact same values because they compile the exact
//! same tables — multiplayer determinism is a compile-time fact rather than
//! a file-distribution contract.
//!
//! The crate is pure content: no behavior, no I/O, no presentation output.
//! Cockpit types are declarative data; the renderer interpreting them lives
//! in the client host.

pub mod cockpit;

pub mod apache;
pub mod blackhawk;
pub mod buff;
pub mod comanche;
pub mod gazelle;
pub mod havoc;
pub mod hind;
pub mod mi8;
pub mod rooivalk;
pub mod scobra;
pub mod tiger;
pub mod werewolf;
pub mod xtrm;

use cg_core::VehicleProfile;
use cockpit::{CockpitLayout, CockpitPlan};

/// The oracle airframe's roster id, spelled lowercase everywhere.
pub const COMANCHE_ID: &str = "comanche";

/// The procedural cockpit content of one airframe: the resolution-independent
/// layout contract plus the builder for the decorative vector plan. The plan
/// is rebuilt only when panel art is generated or the resolution changes, so
/// the builder is a function pointer rather than a cached value.
#[derive(Clone, Copy)]
pub struct CockpitSpec {
    pub layout: CockpitLayout,
    pub build_plan: fn() -> CockpitPlan,
}

/// One flyable aircraft: everything static the sim, the client, and the
/// server need to know about it.
#[derive(Clone, Copy)]
pub struct AircraftSpec {
    /// Stable selection key, lowercase — written to `[aircraft] selection`
    /// in the client config and carried on the wire in multiplayer lobbies.
    pub id: &'static str,
    /// Menu display label.
    pub display_name: &'static str,
    /// Menu ordering: keyed rows sort ahead of unkeyed rows in ascending
    /// order. The Comanche is always row zero regardless.
    pub sort_order: Option<i32>,
    /// Loadout-render camera distance as a percent of the exact frame fit
    /// (100 frames edge-to-edge, larger backs off).
    pub preview_zoom: i64,
    /// Loadout-render vertical framing shift as a percent of the fitted
    /// radius; positive lifts the airframe in frame.
    pub preview_raise: i64,
    /// Sim behavior plus aircraft identity — built on demand because the
    /// deviation literals use runtime float conversion helpers. Cheap: the
    /// conversion is a handful of multiplies, called at mission
    /// construction rather than per tick.
    pub profile: fn() -> VehicleProfile,
    /// Procedural cockpit content. `None` is the canonical retail Comanche
    /// panel, which is not procedural: it composites byte-exact oracle PCX
    /// artwork in the client host.
    pub cockpit: Option<CockpitSpec>,
}

/// The full roster in menu order: the Comanche family first (row zero is
/// always the stock airframe, then the keyed hull variants), then every
/// other airframe alphabetically by id.
pub static ROSTER: &[AircraftSpec] = &[
    comanche::SPEC,
    buff::SPEC,
    xtrm::SPEC,
    apache::SPEC,
    blackhawk::SPEC,
    gazelle::SPEC,
    havoc::SPEC,
    hind::SPEC,
    mi8::SPEC,
    rooivalk::SPEC,
    scobra::SPEC,
    tiger::SPEC,
    werewolf::SPEC,
];

/// Resolve one aircraft id, case-insensitively. Unknown ids return `None` so
/// multiplayer validation can reject them; single-player fallback uses
/// [`resolve_or_comanche`] instead.
pub fn resolve(id: &str) -> Option<&'static AircraftSpec> {
    ROSTER.iter().find(|spec| spec.id.eq_ignore_ascii_case(id))
}

/// Resolve with the Comanche fallback: a stale or hand-edited selection can
/// never leave the player without an airframe.
pub fn resolve_or_comanche(id: &str) -> &'static AircraftSpec {
    resolve(id).unwrap_or(&ROSTER[0])
}

/// Resolve one aircraft id to its multiplayer-authoritative sim profile.
/// Replaces the cfg-parse resolution the shared roster used to perform:
/// same contract (unknown ids are `None`), but the values are compile-time.
pub fn resolve_profile(id: &str) -> Option<VehicleProfile> {
    resolve(id).map(|spec| (spec.profile)())
}

/// The gameplay roster's Comanche profile. This intentionally differs from
/// `cg_core::VehicleProfile::COMANCHE`, which remains the byte-exact oracle
/// baseline for replay and regression comparisons.
pub fn comanche_profile() -> VehicleProfile {
    (ROSTER[0].profile)()
}

/// Every roster id, Comanche first, in menu order. Multiplayer selection
/// UIs and validation iterate this list.
pub fn roster_ids() -> Vec<&'static str> {
    ROSTER.iter().map(|spec| spec.id).collect()
}

// ---- conversion helpers shared by the per-aircraft profile literals ----
//
// These conversions are the roster's authoring vocabulary: human-scale
// numbers (degrees, feet, decimal multipliers) land in the oracle's exact
// integer units with deterministic rounding.

/// Fixed-point multiplier: `scale(1.4)` is the 16.16 encoding of 1.4x.
pub(crate) fn scale(value: f64) -> i32 {
    (value * 65536.0).round() as i32
}

/// Decimal degrees to oracle full-circle signed angle units.
pub(crate) fn deg(value: f64) -> i32 {
    (value * f64::from(cg_mission::ANGLE_UNITS_PER_DEGREE)).round() as i32
}

/// Fuselage-underside constant from a total deployed gear-contact depth in
/// position units: subtracts the stock strut term at full rail deployment
/// (0x50000000). Round-trips exactly: the Comanche's total depth maps back
/// onto feet(9).
pub(crate) fn gear_underside_for_depth(depth: i32) -> i32 {
    depth - cg_mission::unsigned_high_product(5 << 28, 491_517)
}

/// Detection floor in position units, authored in feet.
pub(crate) fn stealth_floor_feet(feet_value: f64) -> i32 {
    (feet_value * cg_mission::position_units_for_feet(1) as f64).round() as i32
}

/// Store caps with the three classes every capped airframe authors; all
/// other classes stay uncapped.
pub(crate) fn caps(cannon: i64, rockets: i64, hellfires: i64) -> Option<cg_core::WeaponStores> {
    Some(cg_core::WeaponStores {
        cannon,
        rockets,
        hellfires,
        stingers: i64::MAX,
        artillery: i64::MAX,
        wingmen: i64::MAX,
        sidewinders: i64::MAX,
        coax: i64::MAX,
    })
}

/// Default ordnance policy shared by the non-Comanche roster: fill with
/// Hellfires first (one round per hardpoint package), then use the remaining
/// hardpoint packages for rockets at the preflight four-per-slot quantum.
/// Stingers default to zero; individual aircraft can still override this
/// field with a bespoke loadout because the profile stores explicit counts.
pub(crate) fn max_hellfires_then_rockets(
    hardpoints: i64,
    caps: Option<cg_core::WeaponStores>,
) -> Option<cg_core::OrdnanceLoadout> {
    let caps = caps?;
    let hardpoints = hardpoints.max(0);
    let hellfires = caps.hellfires.max(0).min(hardpoints);
    let remaining_slots = hardpoints - hellfires;
    let rockets = (caps.rockets.max(0).min(remaining_slots * 4) / 4) * 4;
    Some(cg_core::OrdnanceLoadout {
        rockets,
        stingers: 0,
        hellfires,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comanche_is_row_zero_and_resolves() {
        assert_eq!(ROSTER[0].id, COMANCHE_ID);
        assert_eq!(
            (ROSTER[0].profile)(),
            VehicleProfile {
                cannon_fire_control_refresh_period: 1,
                ..VehicleProfile::COMANCHE
            }
        );
    }

    #[test]
    fn every_roster_id_resolves_and_unknown_ids_do_not() {
        for id in roster_ids() {
            assert!(resolve(id).is_some(), "roster id {id} must resolve");
        }
        assert!(resolve("not-a-helicopter").is_none());
    }

    #[test]
    fn resolution_is_case_insensitive() {
        assert!(resolve("HIND").is_some());
        assert!(resolve("Mi8").is_some());
    }

    #[test]
    fn fallback_yields_comanche_for_unknown_ids() {
        assert_eq!(resolve_or_comanche("no-such-aircraft").id, COMANCHE_ID);
    }

    #[test]
    fn every_roster_airframe_carries_valid_geometry() {
        // Every section must produce a row whose model asset is set and
        // whose attachment positions are non-zero triples.
        for spec in ROSTER {
            let profile = (spec.profile)();
            assert!(!profile.model_asset.is_empty(), "{} carries a model asset", spec.id);
            assert!(profile.hardpoint_count >= 1, "{} hardpoint count", spec.id);
            assert_eq!(
                profile.cannon_fire_control_refresh_period, 1,
                "{} cannon fire control refreshes every tick",
                spec.id
            );
            assert!(
                profile.gun_mount_attachment.iter().any(|&component| component != 0),
                "{} gun mount is a non-origin triple",
                spec.id
            );
            assert!(
                profile.ordnance_attachments[0].iter().any(|&component| component != 0),
                "{} first ordnance station is a non-origin triple",
                spec.id
            );
        }
    }

    #[test]
    fn mined_geometry_pins() {
        // The Apache's inner-left pylon is apah_bod attachment 6 verbatim.
        let apache = resolve_profile("apache").unwrap();
        assert_eq!(apache.ordnance_attachments[0], [-492537, -122335, -555431]);
        assert_eq!(apache.gun_mount_attachment, [-1, -534537, -633015]);
        // The Werewolf's semi-rigid right-side gun: trainable inside its
        // narrow symmetric window, mounted off-center right.
        let werewolf = resolve_profile("werewolf").unwrap();
        assert!(werewolf.trainable_cannon);
        assert!(werewolf.gun_azimuth_min < 0 && werewolf.gun_azimuth_max > 0);
        assert_eq!(werewolf.gun_mount_attachment[0], 205612);
        // The Blackhawk door gunner: a right-side asymmetric window
        // entirely off boresight, one round per tracer.
        let blackhawk = resolve_profile("blackhawk").unwrap();
        assert!(blackhawk.trainable_cannon);
        assert!(blackhawk.gun_azimuth_max < 0, "right-side window is negative");
        assert_eq!(blackhawk.cannon_rounds_per_shot, 1);
        assert!(blackhawk.cannon_rof_scale > cg_core::vehicle::FIXED_ONE);
        // Per-aircraft gear contact: the mined depths deviate every attack
        // airframe from the Comanche's oracle 9-foot fuselage constant,
        // while the Comanche itself keeps stock exactly.
        assert_eq!(
            resolve_profile("comanche").unwrap().gear_underside,
            VehicleProfile::COMANCHE.gear_underside,
        );
        assert!(
            resolve_profile("scobra").unwrap().gear_underside
                > resolve_profile("gazelle").unwrap().gear_underside,
            "the deep-bellied Cobra sits farther off the ground than the Gazelle"
        );
    }

    #[test]
    fn default_ordnance_loadout_pins() {
        let expected = |rockets, hellfires| {
            Some(cg_core::OrdnanceLoadout {
                rockets,
                stingers: 0,
                hellfires,
            })
        };
        for spec in ROSTER {
            let profile = (spec.profile)();
            let loadout = match spec.id {
                "comanche" | "buff" | "xtrm" => None,
                "apache" | "blackhawk" => expected(0, 16),
                "gazelle" => expected(16, 0),
                "havoc" => expected(16, 16),
                "werewolf" => expected(32, 12),
                "hind" => expected(96, 8),
                "mi8" => expected(192, 0),
                "rooivalk" => expected(64, 0),
                "scobra" | "tiger" => expected(16, 8),
                other => panic!("unhandled roster aircraft {other}"),
            };
            assert_eq!(
                profile.default_ordnance_loadout, loadout,
                "{} default ordnance package",
                spec.id
            );
            if let Some(loadout) = loadout {
                let caps = profile.store_caps.expect("defaulted aircraft carry caps");
                assert!(loadout.hellfires <= caps.hellfires, "{} Hellfire cap", spec.id);
                assert!(loadout.rockets <= caps.rockets, "{} rocket cap", spec.id);
                assert_eq!(loadout.rockets % 4, 0, "{} rockets use whole packages", spec.id);
                assert!(
                    loadout.hellfires <= i64::from(u8::MAX)
                        && loadout.stingers <= i64::from(u8::MAX)
                        && loadout.rockets <= i64::from(u8::MAX),
                    "{} default package remains representable in the oracle preflight byte lanes",
                    spec.id
                );
                let occupied_slots = loadout.hellfires + loadout.rockets / 4;
                assert!(
                    occupied_slots <= i64::from(profile.base_hardpoints),
                    "{} default package fits its hardpoint table",
                    spec.id
                );
            }
        }
    }

    #[test]
    fn target_scan_envelope_pins() {
        assert_eq!(
            resolve_profile("comanche").unwrap().target_scan_rear_blind_half_angle,
            None,
            "the stock airframe keeps the oracle mode-specific scan geometry"
        );
        assert_eq!(
            resolve_profile("blackhawk").unwrap().target_scan_rear_blind_half_angle,
            Some(deg(45.0)),
            "the Black Hawk excludes only a ±45-degree blind sector dead aft"
        );
        for spec in ROSTER {
            if spec.id != "blackhawk" {
                assert_eq!(
                    (spec.profile)().target_scan_rear_blind_half_angle,
                    None,
                    "{} keeps stock target-scan geometry",
                    spec.id
                );
            }
        }
    }

    #[test]
    fn tuned_armament_pins() {
        let hind = resolve_profile("hind").unwrap();
        assert!(hind.trainable_cannon);
        assert_eq!(hind.gun_azimuth_min, -deg(15.0));
        assert_eq!(hind.gun_azimuth_max, deg(10.0));
        assert_eq!(hind.gun_elevation_min, -deg(50.0));
        assert_eq!(hind.gun_elevation_max, deg(20.0));
        assert_eq!(hind.cannon_payload, 10);
        assert_eq!(hind.cannon_rof_scale, scale(0.6));
        assert_eq!(hind.cannon_sound, "TANKBOOM.WAV");
        let hind_upper = hind.secondary_cannon_mount.unwrap();
        assert_eq!(hind_upper.aim, cg_core::vehicle::CannonMountAim::SlaveToPrimary);
        assert_eq!(hind_upper.cadence_phase_offset, 128);
        assert!(hind_upper.attachment[2] > hind.gun_mount_attachment[2]);
        assert_eq!(hind_upper.rof_scale, scale(0.6));
        assert!(hind.beam_riding_atgm);

        let hip = resolve_profile("mi8").unwrap();
        assert!(hip.beam_riding_atgm);
        assert_eq!(hip.cannon_payload, 25);
        assert_eq!(hip.pedal_gain, 3104);
        assert_eq!(hip.cannon_rof_scale, scale(0.325));
        assert_eq!(hip.cannon_sound, "TANKBOOM.WAV");

        let havoc = resolve_profile("havoc").unwrap();
        assert!(havoc.beam_riding_atgm);
        assert_eq!(havoc.hull_override, Some(30));
        assert_eq!(havoc.gun_azimuth_min, -deg(100.0));
        assert_eq!(havoc.gun_azimuth_max, deg(100.0));

        let werewolf = resolve_profile("werewolf").unwrap();
        assert!(werewolf.beam_riding_atgm);
        assert_eq!(werewolf.hull_override, Some(28));
        assert_eq!(werewolf.pedal_gain, 5358);
        assert_eq!(werewolf.cannon_rof_scale, scale(1.1));

        let scobra = resolve_profile("scobra").unwrap();
        assert_eq!(scobra.hull_override, Some(20));

        let rooivalk = resolve_profile("rooivalk").unwrap();
        assert!(rooivalk.beam_riding_atgm);
        assert_eq!(rooivalk.cannon_rof_scale, scale(1.2));

        let apache = resolve_profile("apache").unwrap();
        assert_eq!(apache.default_cannon_rounds, Some(1200));
        assert_eq!(apache.store_caps.unwrap().cannon, 1200);

        let gazelle = resolve_profile("gazelle").unwrap();
        assert!(gazelle.beam_riding_atgm);
        assert_eq!(gazelle.hull_override, Some(16));
        assert!(gazelle.trainable_cannon);
        assert_eq!(gazelle.default_cannon_rounds, Some(2400));
        assert_eq!(gazelle.store_caps.unwrap().cannon, 2400);
        assert_eq!(gazelle.cannon_fire_control_refresh_period, 1);
        assert_eq!(gazelle.cannon_sound, "GUN.WAV");
        let gazelle_left = gazelle.secondary_cannon_mount.unwrap();
        assert_eq!(gazelle_left.aim, cg_core::vehicle::CannonMountAim::Independent);
        assert_eq!(gazelle_left.cadence_phase_offset, 128);
        assert_eq!(gazelle.gun_mount_attachment[0], 377864);
        assert_eq!(gazelle_left.attachment[0], -366659);
        let blackhawk = resolve_profile("blackhawk").unwrap();
        assert_eq!(blackhawk.default_cannon_rounds, Some(3000));
        assert_eq!(blackhawk.store_caps.unwrap().cannon, 3000);
        assert_eq!(blackhawk.cannon_sound, "CANNON.WAV");
        assert_eq!(
            blackhawk.cannon_battery_mode,
            cg_core::vehicle::CannonBatteryMode::SideExclusive
        );
        let blackhawk_left = blackhawk.secondary_cannon_mount.unwrap();
        assert_eq!(blackhawk_left.azimuth_min, deg(20.0));
        assert_eq!(blackhawk_left.azimuth_max, deg(130.0));
        assert_eq!(blackhawk_left.attachment[0], -blackhawk.gun_mount_attachment[0]);
    }
}
