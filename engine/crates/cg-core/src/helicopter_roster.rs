//! Shared multiplayer aircraft roster resolution.
//!
//! Single-player aircraft selection reads the user-editable `helicopters.cfg`
//! beside the game config. Multiplayer cannot: every peer and the server
//! must resolve the same aircraft id to the same [`VehicleProfile`], so the
//! shipped file is embedded here verbatim and authority-locked. The include
//! path is the same `engine/helicopters.cfg` the client registry validates
//! against, keeping one source of truth for both.
//!
//! Resolution is deterministic: the Comanche stock baseline always resolves
//! (it is the oracle airframe every fallback depends on), additional ids
//! resolve only when the embedded file carries their section.

use crate::{Config, VehicleProfile};

/// The oracle airframe's roster id, spelled lowercase everywhere.
pub const COMANCHE_ID: &str = "comanche";

/// The shipped roster file, embedded verbatim. Hosts validate this exact
/// text in their registry tests, so the multiplayer resolution can never
/// drift from the single-player defaults.
pub const EMBEDDED_HELICOPTERS_CFG: &str = include_str!("../../../helicopters.cfg");

fn embedded_config() -> Config {
    Config::parse(EMBEDDED_HELICOPTERS_CFG)
}

fn apply_section(config: &Config, section: &str) -> VehicleProfile {
    if config
        .section_names()
        .iter().any(|name| name.eq_ignore_ascii_case(section))
    {
        VehicleProfile::COMANCHE.apply_config(config, section)
    } else {
        VehicleProfile::COMANCHE
    }
}

/// Resolve one aircraft id to its multiplayer-authoritative profile.
///
/// `comanche` always resolves (to the stock baseline, or the file's
/// `[comanche]` overlay when the shipped file carries one). Any other id
/// resolves only when the embedded roster carries its section; unknown ids
/// return `None` so callers can fall back or reject. Ids match
/// case-insensitively, mirroring config section lookup.
pub fn resolve_multiplayer_profile(aircraft_id: &str) -> Option<VehicleProfile> {
    let config = embedded_config();
    if aircraft_id.eq_ignore_ascii_case(COMANCHE_ID) {
        return Some(apply_section(&config, COMANCHE_ID));
    }
    config
        .section_names()
        .into_iter()
        .find(|section| section.eq_ignore_ascii_case(aircraft_id))
        .map(|section| apply_section(&config, &section))
}

/// Every aircraft id the embedded roster carries, Comanche first, in file
/// order. Multiplayer selection UIs and validation iterate this list.
pub fn multiplayer_roster_ids() -> Vec<String> {
    let mut ids = vec![COMANCHE_ID.to_string()];
    for section in embedded_config().section_names() {
        if !section.eq_ignore_ascii_case(COMANCHE_ID) && !ids.iter().any(|id| id == section) {
            ids.push(section.to_string());
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comanche_resolves() {
        resolve_multiplayer_profile("comanche").expect("comanche resolves");
    }

    #[test]
    fn shipped_sections_resolve_and_unknown_ids_do_not() {
        for id in multiplayer_roster_ids() {
            assert!(
                resolve_multiplayer_profile(&id).is_some(),
                "roster id {id} must resolve"
            );
        }
        assert!(resolve_multiplayer_profile("not-a-helicopter").is_none());
    }

    #[test]
    fn resolution_is_case_insensitive() {
        assert!(resolve_multiplayer_profile("HIND").is_some());
        assert!(resolve_multiplayer_profile("Mi8").is_some());
    }
}
