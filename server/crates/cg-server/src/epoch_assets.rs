//! Shared server-epoch construction substrate.
//!
//! Epochs build their asset stack here: the mission-bundle extraction,
//! retail-archive VFS mount, mission-stem resolution, and the mapping from
//! lobby modifiers onto the shared `cg-mission-build` construction options.
//! The simulation itself is built by `cg_mission_build::build_mission`, the
//! same implementation the interactive client calls.

use cg_asset::vfs::Vfs;
use cg_mission_build::MissionBuildOptions;
use cg_mission::LoadoutStores;
use std::path::PathBuf;

/// Everything needed to construct one server simulation epoch. Resolved by
/// the lobby at START from the servable mission bundle and locked modifiers.
pub struct EpochAssetConfig {
    /// Directory containing `Cgold.pff`/`Resource.pff`/`Kdv.pff`.
    pub asset_dir: PathBuf,
    /// Servable mission bundle (stored zip). Parsed into a private in-memory
    /// layer containing exactly the client's verified download bytes.
    pub mission_bytes: Vec<u8>,
    /// `retail:<stem>` or `custom:<id>` — stem resolution mirrors the
    /// client's `lobby_mission_stem`.
    pub mission_ref: String,
    /// Absolute epoch counter stamped into START and world state.
    pub epoch: u32,
    /// Sorted lobby slots in sim-lane order (lane i ↔ `lane_slots[i]`).
    pub lane_slots: Vec<u8>,
    /// Per-lane preflight loadout selections (parallel to `lane_slots`).
    pub lane_loadouts: Vec<Option<LoadoutStores>>,
    /// Per-lane airframe profiles resolved from roster aircraft selections
    /// against the embedded shared roster (parallel to `lane_slots`).
    /// Lanes without a selection — and every lane when the lobby forbids
    /// aircraft selection — carry the gameplay roster Comanche profile.
    pub lane_vehicles: Vec<cg_core::VehicleProfile>,
    /// Per-lane full platform selections (parallel to `lane_slots`).
    /// Aircraft lanes wrap the same profile as `lane_vehicles`; ground
    /// lanes carry the driveable ground vehicle selection.
    pub lane_platforms: Vec<cg_core::PlayerPlatform>,
    /// Deterministic construction options resolved from lobby modifiers.
    pub options: MissionBuildOptions,
    /// `ammo_multiplier` applied by `set_player_slot_loadout`.
    pub ammo_multiplier: f64,
    /// Lobby `death_policy` locked at START.
    pub death_policy: String,
}

/// Parse a stored (uncompressed) ZIP bundle into a flat in-memory file set.
/// Names are validated exactly as the former loose-file extraction layer
/// validated them; keeping the layer in memory removes cross-lobby temp-dir
/// collisions, cleanup lifetime, and shared-directory symlink concerns.
fn parse_stored_zip(bundle: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let entries = cg_asset::stored_zip::parse(bundle).map_err(|error| error.to_string())?;
    let mut files = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.name.is_empty()
            || entry.name.contains('/')
            || entry.name.contains('\\')
            || entry.name.contains("..")
        {
            return Err(format!("unsafe zip entry name {:?}", entry.name));
        }
        files.push((entry.name.to_string(), entry.data.to_vec()));
    }
    Ok(files)
}

/// Mission stem resolution — identical to the client's `lobby_mission_stem`:
/// `retail:` refs name the stem directly, custom missions take the
/// `<STEM>.MIS` entry inside the bundle.
fn resolve_stem(mission_ref: &str, bundle_names: &[String]) -> Result<String, String> {
    if let Some(stem) = mission_ref.strip_prefix("retail:") {
        return Ok(stem.to_string());
    }
    bundle_names
        .iter()
        .find(|name| name.to_ascii_lowercase().ends_with(".mis"))
        .map(|name| name[..name.len() - 4].to_string())
        .ok_or_else(|| format!("mission bundle for {mission_ref} contains no .MIS entry"))
}

/// Build the epoch's asset stack: retail archives in client mount order
/// (Cgold, Resource, Kdv) plus the verified bundle as the top loose layer.
pub(crate) fn build_epoch_vfs(config: &EpochAssetConfig) -> Result<(Vfs, String), String> {
    let mut vfs = Vfs::new();
    for archive in ["Cgold.pff", "Resource.pff", "Kdv.pff"] {
        let path = config.asset_dir.join(archive);
        if path.exists() {
            vfs.mount_pff(&path)
                .map_err(|error| format!("mount {archive}: {error}"))?;
        }
    }
    let mut bundle_names = Vec::new();
    if !config.mission_bytes.is_empty() {
        let bundle_files = parse_stored_zip(&config.mission_bytes)?;
        bundle_names = bundle_files.iter().map(|(name, _)| name.clone()).collect();
        vfs.mount_memory_files_override(bundle_files);
    }
    let stem = resolve_stem(&config.mission_ref, &bundle_names).or_else(|_| {
        config
            .mission_ref
            .strip_prefix("retail:")
            .map(str::to_string)
            .ok_or_else(|| "no mission stem".to_string())
    })?;
    Ok((vfs, stem))
}

/// Map lobby modifiers + roster loadouts onto [`MissionBuildOptions`]. Flight
/// tuning is pinned to oracle defaults: the server is the sole tuning
/// authority and the client applies the same profile from the protocol
/// contract rather than its local config. The three gameplay enhancement
/// booleans are the lobby's atomic settings. The authoritative server always
/// installs player lanes — even a one-player lobby steps through
/// `step_multiplayer`.
pub fn options_from_modifiers(
    modifiers: &crate::proto::Modifiers,
    gameplay_tuning: Option<cg_core::sim::GameplayTuning>,
    player_count: usize,
    enhanced_rockets: bool,
    enhanced_cannon: bool,
    enhanced_hellfires: bool,
) -> MissionBuildOptions {
    MissionBuildOptions {
        player_count,
        local_slot: 0,
        install_player_lanes: true,
        flight_tuning: cg_core::FlightTuning::oracle(),
        gameplay_tuning,
        sim_modifiers: cg_core::sim::SimModifiers {
            player_damage_scale: modifiers.player_damage_scale,
            enemy_damage_scale: modifiers.enemy_damage_scale,
            infinite_ammo: modifiers.infinite_ammo,
            invulnerable_players: modifiers.invulnerable_players,
        },
        ammo_multiplier: modifiers.ammo_multiplier,
        enhanced_rockets,
        enhanced_cannon,
        enhanced_hellfires,
        preflight_stores: None,
        collisions_enabled: true,
        // Baseline airframe: the per-lane override vector `slot_vehicles`
        // is installed from `EpochAssetConfig::lane_vehicles` once the
        // options reach the epoch build; the construction default is the
        // oracle Comanche profile, which reproduces oracle behavior
        // bit-exactly.
        vehicle: cg_core::VehicleProfile::COMANCHE,
        slot_vehicles: Vec::new(),
        platform: cg_core::PlayerPlatform::COMANCHE,
        slot_platforms: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lobby_enhanced_hellfires_reaches_shared_mission_construction() {
        let options = options_from_modifiers(
            &crate::proto::Modifiers::default(),
            None,
            2,
            false,
            false,
            true,
        );
        assert!(options.enhanced_hellfires);
        assert!(options.install_player_lanes);
        assert_eq!(options.player_count, 2);
    }
}
