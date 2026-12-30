//! Player-helicopter registry: the host adapter over the baked roster.
//!
//! The roster itself lives in `cg-aircraft`: one Rust module per airframe
//! carrying the sim profile (typed deviations over the Comanche baseline),
//! presentation metadata, and cockpit content, all compile-time baked into
//! the binary. Single-player, multiplayer, and the dedicated server resolve
//! the exact same tables, so roster consistency is a compile-time fact
//! rather than a file-distribution contract.
//!
//! This module adapts the static specs into the owned definition rows the
//! menu runtime threads around, and carries the one client-only resolution
//! rule (the mission type-list player-variant mapping).

use cg_core::VehicleProfile;

/// The oracle airframe's registry id. Selection state, config values, and
/// fallbacks all spell it lowercase.
pub(crate) const COMANCHE_ID: &str = cg_aircraft::COMANCHE_ID;

/// One flyable aircraft: sim behavior plus the host metadata needed to
/// present and load it. Built once from the static `cg-aircraft` spec; the
/// owned shape is what the menu runtime's selection state expects.
pub(crate) struct HelicopterDefinition {
    /// The stable selection key.
    pub(crate) id: String,
    /// Menu display label.
    pub(crate) display_name: String,
    /// Menu-ordering key. Rows carrying it sort ahead of unkeyed rows in
    /// ascending order; the Comanche is always row zero regardless.
    pub(crate) sort_order: Option<i32>,
    /// Loadout-render camera distance as a percent of the exact fit
    /// (100 frames the airframe edge-to-edge, larger backs off).
    pub(crate) preview_zoom: i64,
    /// Loadout-render vertical framing shift as a percent of the fitted
    /// radius; positive lifts the airframe in frame.
    pub(crate) preview_raise: i64,
    /// Sim behavior plus aircraft identity (model asset, cannon sound) -
    /// the value threaded into mission construction. Ground rows carry
    /// the Comanche profile as an inert placeholder; every aircraft
    /// consumer must branch on [`Self::ground`] first.
    pub(crate) profile: VehicleProfile,
    /// Ground-vehicle selection facts. `Some` marks the row as a
    /// player-driveable ground vehicle (player-ground-vehicles spec §5):
    /// the launch resolution produces the ground platform instead of an
    /// airframe, and aircraft-specific presentation (hardpoints, EFAMS,
    /// cockpit) does not apply.
    pub(crate) ground: Option<cg_core::GroundVehicleProfile>,
}

impl HelicopterDefinition {
    /// Full platform selection for mission construction.
    pub(crate) fn platform(&self) -> cg_core::PlayerPlatform {
        match self.ground {
            Some(ground) => cg_core::PlayerPlatform::Ground(ground),
            None => cg_core::PlayerPlatform::Aircraft(self.profile),
        }
    }

    /// Ownship/preview model asset for either platform kind.
    pub(crate) fn model_asset(&self) -> &'static str {
        match self.ground {
            Some(ground) => ground.model_asset,
            None => self.profile.model_asset,
        }
    }
}

fn definition_for(spec: &cg_aircraft::AircraftSpec) -> HelicopterDefinition {
    HelicopterDefinition {
        id: spec.id.to_string(),
        display_name: spec.display_name.to_string(),
        sort_order: spec.sort_order,
        preview_zoom: spec.preview_zoom,
        preview_raise: spec.preview_raise,
        profile: (spec.profile)(),
        ground: None,
    }
}

fn ground_definition_for(spec: &cg_vehicles::VehicleSpec) -> HelicopterDefinition {
    HelicopterDefinition {
        id: spec.id.to_string(),
        display_name: spec.display_name.to_string(),
        sort_order: Some(spec.sort_order),
        preview_zoom: spec.preview_zoom,
        preview_raise: spec.preview_raise,
        profile: VehicleProfile::COMANCHE,
        ground: Some((spec.profile)()),
    }
}

/// The aircraft registry in menu order: the Comanche family first (row
/// zero is always the stock airframe), then the rest of the roster, then
/// the driveable ground vehicles. One constructor serves both
/// single-player and multiplayer — the baked roster is the single source
/// of truth for both.
pub(crate) fn load_helicopter_registry() -> Vec<HelicopterDefinition> {
    cg_aircraft::ROSTER
        .iter()
        .map(definition_for)
        .chain(cg_vehicles::ROSTER.iter().map(ground_definition_for))
        .collect()
}

/// The multiplayer aircraft registry. Identical to the single-player
/// registry now that the roster is baked: every peer and the server
/// compile the same tables.
pub(crate) fn embedded_multiplayer_registry() -> Vec<HelicopterDefinition> {
    load_helicopter_registry()
}

/// Apply per-player ground-driving preferences over the roster defaults.
/// Called wherever the owned registry is (re)built, since the override
/// lives on the profile copies inside the rows.
pub(crate) fn apply_ground_preferences(
    helicopters: &mut [HelicopterDefinition],
    invert_reverse_steering: bool,
) {
    for definition in helicopters {
        if let Some(ground) = definition.ground.as_mut() {
            ground.drive.invert_reverse_steering = invert_reverse_steering;
        }
    }
}

/// Map a mission type-list slot-0 record name to its registry id. The
/// oracle authors the player type as `PLAYER`, `PLAYBUFF`, or `PLAYXTRM`;
/// stripping the `PLAY` prefix yields the variant id, with the bare
/// record meaning the stock airframe. Anything else is not a recognized
/// player variant and yields no default.
pub(crate) fn mission_player_type_selection(type_record: &str) -> Option<&'static str> {
    let upper = type_record.trim().to_ascii_uppercase();
    let stripped = upper.strip_prefix("PLAY")?;
    match stripped {
        "ER" => Some(COMANCHE_ID),
        "BUFF" => Some("buff"),
        "XTRM" => Some("xtrm"),
        _ => None,
    }
}

/// Resolve a selection id against the registry, falling back to the
/// Comanche when the id is absent or unknown - a stale or hand-edited
/// selection can never leave the player without an airframe.
pub(crate) fn resolve_helicopter<'a>(
    registry: &'a [HelicopterDefinition],
    id: &str,
) -> &'a HelicopterDefinition {
    registry
        .iter()
        .find(|row| row.id.eq_ignore_ascii_case(id))
        .unwrap_or(&registry[0])
}

/// Shared-roster display label for a lobby platform selection id. Unknown
/// ids resolve through the same Comanche fallback as selection itself.
pub(crate) fn embedded_multiplayer_display_name(id: &str) -> &'static str {
    if let Some(spec) = cg_aircraft::resolve(id) {
        return spec.display_name;
    }
    if let Some(spec) = cg_vehicles::resolve(id) {
        return spec.display_name;
    }
    cg_aircraft::ROSTER[0].display_name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comanche_is_row_zero_with_stock_profile() {
        let registry = load_helicopter_registry();
        assert_eq!(registry[0].id, COMANCHE_ID);
        assert_eq!(registry[0].profile, (cg_aircraft::ROSTER[0].profile)());
    }

    #[test]
    fn registry_covers_the_full_baked_roster() {
        let registry = load_helicopter_registry();
        assert_eq!(registry.len(), cg_aircraft::ROSTER.len() + cg_vehicles::ROSTER.len());
        for spec in cg_aircraft::ROSTER {
            let row = resolve_helicopter(&registry, spec.id);
            assert_eq!(row.id, spec.id);
            assert_eq!(row.profile, (spec.profile)());
            assert!(row.ground.is_none());
        }
        for spec in cg_vehicles::ROSTER {
            let row = resolve_helicopter(&registry, spec.id);
            assert_eq!(row.id, spec.id);
            assert_eq!(row.ground, Some((spec.profile)()));
        }
    }

    #[test]
    fn ground_rows_resolve_to_ground_platforms() {
        let registry = load_helicopter_registry();
        let row = resolve_helicopter(&registry, "brdm");
        assert!(matches!(row.platform(), cg_core::PlayerPlatform::Ground(_)));
        assert_eq!(row.model_asset(), "BRDM.AI");
    }

    #[test]
    fn resolve_falls_back_for_unknown_ids() {
        let registry = load_helicopter_registry();
        let row = resolve_helicopter(&registry, "no-such-aircraft");
        assert_eq!(row.id, COMANCHE_ID);
    }

    #[test]
    fn mission_player_type_maps_oracle_variant_records() {
        assert_eq!(mission_player_type_selection("PLAYER"), Some(COMANCHE_ID));
        assert_eq!(mission_player_type_selection("player"), Some(COMANCHE_ID));
        assert_eq!(mission_player_type_selection("PLAYBUFF"), Some("buff"));
        assert_eq!(mission_player_type_selection("PLAYXTRM"), Some("xtrm"));
        assert_eq!(mission_player_type_selection("APACHE"), None);
        assert_eq!(mission_player_type_selection("PLAY"), None);
    }

    #[test]
    fn display_name_resolution_uses_the_baked_roster() {
        assert_eq!(embedded_multiplayer_display_name("apache"), "AH-64D Apache Longbow");
        assert_eq!(embedded_multiplayer_display_name("HIND"), "Mi-24 Hind");
        assert_eq!(embedded_multiplayer_display_name("brdm"), "BRDM-2");
        assert_eq!(embedded_multiplayer_display_name("bogus"), "RAH-66 Comanche");
    }
}
