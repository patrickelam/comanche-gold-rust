//! Host-neutral deterministic mission construction.
//!
//! This crate is the single implementation both the interactive client
//! (the interactive client and the dedicated server) call to build a
//! mission world: it loads `.MIS`/terrain through an [`AssetSource`],
//! applies explicit construction [`MissionBuildOptions`], and produces the
//! deterministic [`cg_core::Sim`] plus the spawn metadata hosts need
//! (STARTPOS table, player object ids, per-object type/model facts for
//! render bindings).
//!
//! Everything here is presentation-free: no textures, cockpit art, HUD
//! fonts, audio, windowing, or host configuration. Hosts resolve their own
//! options (config file, lobby modifiers, CLI flags) and then perform
//! presentation work on the returned [`MissionBuild`]. `cg-core` never sees
//! asset IO; all file access stays behind [`AssetSource`] in this crate.
//!
//! Equivalence contract: for the same mission stem, player count,
//! modifiers, and applied input schedule, every host must produce the same
//! `Sim::digest()` sequence. `docs/specs/modern-multiplayer.md` documents
//! the contract; the construction-parity tests pin it.

mod player;
mod spawn;
mod world;

pub use player::PlayerSpawnOutput;
pub use spawn::{
    spawn_mission_objects, type_collision_profile, type_model_vertical_extent,
    MissionObjectSpawn, MissionStartSlot, MissionStartSlots, SpawnedMissionObjects,
};
pub use world::{
    compile_mission_trigger_rules, compile_radar_objective_seeds, effective_mission_stores,
    elev_scale, load_mission, load_mission_and_terrain, mission_waypoint_host_position,
    player_placement_attitude,
};

use cg_asset::vfs::AssetSource;
use cg_core::sim::{CollisionProfile, SimModifiers};
use cg_core::Sim;
use cg_render::Terrain;
use std::rc::Rc;

/// Oracle lane-1 character probe in object-position units. The character
/// byte read truncates to the containing level-0 cell; unlike the direct
/// packed-height readers it does not round by half a cell first.
fn terrain_character_world(terrain: &Terrain, x: i32, z: i32) -> u8 {
    terrain.character_at(x >> 19, z >> 19)
}

/// Construction-time options mirroring the deterministic inputs mission
/// setup resolves on each host. These values are fixed before tick 0 and
/// shared by the parity harness so every host's construction digests agree.
#[derive(Debug, Clone)]
pub struct MissionBuildOptions {
    /// Active player count (1..=10) — the oracle's `DAT_0040eb48` analogue.
    pub player_count: usize,
    /// Workspace lane index passed to `init_player_slots`. The server always
    /// uses 0; `digest()` does not hash lane identity, so this is
    /// presentation-only on clients.
    pub local_slot: usize,
    /// Whether `init_player_slots` runs inside construction. Dedicated
    /// servers always install lanes — even a one-player lobby steps through
    /// `step_multiplayer`. Interactive single-player sessions leave this
    /// false so their ordinary `step` path stays untouched; the multiplayer
    /// client wrapper installs lanes for its solo-on-a-lobby case instead.
    pub install_player_lanes: bool,
    /// Resolved flight tuning (model + assists). The server pins the
    /// authoritative profile for the epoch; the client resolves config +
    /// CLI overrides.
    pub flight_tuning: cg_core::FlightTuning,
    /// START-locked gameplay tuning profile (`sim.tuning`); `None`
    /// resolves to stock exactly like the legacy `unwrap_or_default`.
    pub gameplay_tuning: Option<cg_core::sim::GameplayTuning>,
    /// START-locked damage/ammo/invulnerability modifiers.
    pub sim_modifiers: SimModifiers,
    /// Lobby `ammo_multiplier` applied to mission-header stores.
    pub ammo_multiplier: f64,
    /// `modifiers.custom_flags["enhanced_rockets"]` resolved value.
    pub enhanced_rockets: bool,
    /// `modifiers.custom_flags["enhanced_cannon"]` resolved value.
    pub enhanced_cannon: bool,
    /// `modifiers.custom_flags["enhanced_hellfires"]` resolved value.
    pub enhanced_hellfires: bool,
    /// Player-adjusted preflight ordnance bytes. `None` lets construction
    /// use the aircraft-authored package when present, falling back to the
    /// mission-header stores; multiplayer passes `None` here because its
    /// per-lane roster selections are applied after lane initialization.
    pub preflight_stores: Option<cg_mission::LoadoutStores>,
    /// `--collisions-off` analogue; authoritative lobbies always run with
    /// collisions enabled, but the option keeps parity with the client
    /// builder for equivalence tests.
    pub collisions_enabled: bool,
    /// Player aircraft behavioral profile. `VehicleProfile::COMANCHE`
    /// reproduces oracle behavior bit-exactly; once aircraft selection
    /// exists this is a START-locked input identical on every peer.
    pub vehicle: cg_core::VehicleProfile,
    /// Per-slot airframe profiles in roster order for multiplayer
    /// aircraft selection. Empty means every slot flies `vehicle`,
    /// reproducing the uniform-airframe construction exactly; short
    /// slices fall back to `vehicle` past their end.
    pub slot_vehicles: Vec<cg_core::VehicleProfile>,
    /// Full player platform selection. Legacy callers still populate
    /// `vehicle`/`slot_vehicles`; construction treats those as aircraft
    /// platforms when this newer lane carries its Comanche default.
    /// Ground selections must populate this lane explicitly.
    pub platform: cg_core::PlayerPlatform,
    /// Per-slot platform selections in roster order. Empty entries fall
    /// back first to `slot_vehicles` and then to `platform`, preserving
    /// the legacy aircraft-only construction exactly.
    pub slot_platforms: Vec<cg_core::PlayerPlatform>,
}

impl Default for MissionBuildOptions {
    fn default() -> Self {
        MissionBuildOptions {
            player_count: 1,
            local_slot: 0,
            install_player_lanes: true,
            flight_tuning: cg_core::FlightTuning::oracle(),
            gameplay_tuning: None,
            sim_modifiers: SimModifiers::default(),
            ammo_multiplier: 1.0,
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            preflight_stores: None,
            collisions_enabled: true,
            vehicle: cg_core::VehicleProfile::COMANCHE,
            slot_vehicles: Vec::new(),
            platform: cg_core::PlayerPlatform::COMANCHE,
            slot_platforms: Vec::new(),
        }
    }
}

/// Resolve the workspace platform across the legacy aircraft-only and
/// current platform-aware construction surfaces. A non-default `vehicle`
/// means an older aircraft-selection caller; a non-default `platform` is
/// the newer explicit selection and wins ties.
fn workspace_platform(options: &MissionBuildOptions) -> cg_core::PlayerPlatform {
    if options.platform != cg_core::PlayerPlatform::COMANCHE
        || options.vehicle == cg_core::VehicleProfile::COMANCHE
    {
        options.platform
    } else {
        cg_core::PlayerPlatform::Aircraft(options.vehicle)
    }
}

/// Resolve one multiplayer slot's platform with legacy aircraft fallback.
fn slot_platform(options: &MissionBuildOptions, slot: usize) -> cg_core::PlayerPlatform {
    if let Some(platform) = options.slot_platforms.get(slot).copied() {
        return platform;
    }
    if let Some(vehicle) = options.slot_vehicles.get(slot).copied() {
        return cg_core::PlayerPlatform::Aircraft(vehicle);
    }
    workspace_platform(options)
}

/// The constructed mission world: the deterministic sim plus everything a
/// host needs to finish presentation setup without re-running construction.
pub struct MissionBuild {
    /// The fully constructed simulation: objects, player slots, stores,
    /// flight/terrain services, triggers, and objective lanes installed.
    pub sim: Sim,
    /// Terrain the sim samplers close over; hosts render from the same
    /// instance the construction probes used.
    pub terrain: Rc<Terrain>,
    /// Mission master palette produced by the terrain load.
    pub palette: Box<[[u8; 3]; 256]>,
    /// Parsed mission document (`None` on the stem-terrain fallback path).
    pub mission: Option<cg_mission::Mission>,
    /// Mission-object spawn records + type table + STARTPOS slots.
    pub spawns: SpawnedMissionObjects,
    /// Player object handles in roster/lane order (slot 0 first).
    pub player_object_ids: Vec<cg_core::ObjectId>,
    /// Player-model collision profile for remote-player render bindings.
    pub player_collision: Option<CollisionProfile>,
    /// Parsed PLAYER.AI type for remote-player plot bindings.
    pub player_objtype: Option<Rc<cg_mission::ObjectType>>,
    /// Per-slot airframe type records in roster order - multiplayer pilots
    /// may fly different helicopters, so each remote player's render model
    /// binds from its own slot's record rather than the shared PLAYER.AI.
    pub player_slot_objtypes: Vec<Option<Rc<cg_mission::ObjectType>>>,
    /// Per-slot collision profiles in roster order, parallel to
    /// `player_slot_objtypes`.
    pub player_slot_collisions: Vec<Option<CollisionProfile>>,
    /// Mission stem the world was built from.
    pub stem: String,
}

/// Final construction-time cannon count for one airframe: lobby ammunition
/// scaling first, gameplay tuning second, and the airframe cap last. This
/// is the same ordering the other expendable lanes receive in the main
/// construction block; centralizing it keeps mixed-aircraft multiplayer
/// lanes bit-identical to the single-player workspace lane.
fn airframe_cannon_rounds(
    base_rounds: i64,
    ammo_multiplier: f64,
    player_tuning: cg_core::sim::GroupTuning,
    vehicle: cg_core::VehicleProfile,
) -> i64 {
    let scaled = (base_rounds as f64 * ammo_multiplier).round().max(0.0) as i64;
    let tuned = player_tuning.scale_ammo_store(scaled, false);
    vehicle
        .store_caps
        .map(|caps| tuned.min(caps.cannon))
        .unwrap_or(tuned)
}

/// Whether this construction may replace the mission's three ordnance lanes
/// with an aircraft-authored starting package. Manual preflight bytes always
/// win, and the fixed-loadout header byte keeps training missions on their
/// authored stores even though their control state is uninitialized.
fn aircraft_starting_ordnance(
    fixed_loadout_suppression: i32,
    preflight_stores: Option<cg_mission::LoadoutStores>,
    vehicle: cg_core::VehicleProfile,
) -> Option<cg_core::OrdnanceLoadout> {
    if preflight_stores.is_none() && fixed_loadout_suppression as u8 == 0 {
        vehicle.default_ordnance_loadout
    } else {
        None
    }
}

/// Starting rocket/Stinger/Hellfire counts for one lane: the airframe's
/// authored package when present, otherwise the mission-header source counts.
fn lane_starting_ordnance(
    header: &cg_mission::MissionHeader,
    vehicle: cg_core::VehicleProfile,
) -> cg_core::OrdnanceLoadout {
    vehicle.default_ordnance_loadout.unwrap_or(cg_core::OrdnanceLoadout {
        rockets: i64::from(header.rockets),
        stingers: i64::from(header.stingers),
        hellfires: i64::from(header.hellfire),
    })
}

fn empty_stores() -> cg_core::WeaponStores {
    cg_core::WeaponStores {
        cannon: 0,
        rockets: 0,
        stingers: 0,
        hellfires: 0,
        artillery: 0,
        wingmen: 0,
        sidewinders: 0,
        coax: 0,
    }
}

/// Resolve a ground vehicle's weapon table into runtime and capacity
/// stores. The table is the source of truth for every lane except when the
/// vehicle carries a preflight hardpoint fit: then the Rockets/Stingers
/// lanes are loadout-driven and the preflight byte counts overwrite the
/// roster capacities for the allowed families. Lobby ammunition scaling
/// and player finite-ammo tuning compose exactly like the roster lanes.
pub fn ground_stores(
    ground: cg_core::GroundVehicleProfile,
    ammo_multiplier: f64,
    player_tuning: cg_core::sim::GroupTuning,
    preflight_stores: Option<cg_mission::LoadoutStores>,
) -> (cg_core::WeaponStores, cg_core::WeaponStores, cg_core::WeaponSlot) {
    let mut runtime = empty_stores();
    let mut capacity = empty_stores();
    for weapon in ground.weapons {
        let scaled = (weapon.capacity as f64 * ammo_multiplier).round().max(0.0) as i64;
        let tuned = player_tuning.scale_ammo_store(scaled, weapon.slot != cg_core::WeaponSlot::Cannon);
        *capacity.ammunition_mut(weapon.slot) = tuned;
        // The oracle's byte-wide expendable truncation would gut machine-gun
        // scale loads (a 2000-round coax silences after 208 rounds), and no
        // byte fidelity is at stake: ground vehicles are a player-only proof
        // path with no legacy lane consumer. Runtime keeps the full count.
        *runtime.ammunition_mut(weapon.slot) = tuned;
    }
    if let (Some(loadout), Some(stores)) = (ground.loadout, preflight_stores) {
        // The screen's count lanes are already round counts (the oracle
        // quanta of 4 rockets / 2 stingers per slot are baked into the
        // increment step). Only families the vehicle allows may override:
        // a disallowed family can never increment on screen, so a nonzero
        // byte here means a tampered or stale flow and stays roster-fixed.
        for (slot, allowed, count) in [
            (cg_core::WeaponSlot::Rockets, loadout.rockets_allowed, stores.rockets),
            (cg_core::WeaponSlot::Stingers, loadout.stingers_allowed, stores.stingers),
            (cg_core::WeaponSlot::Hellfires, loadout.hellfires_allowed, stores.hellfires),
        ] {
            if allowed {
                let scaled = (f64::from(count) * ammo_multiplier).round().max(0.0) as i64;
                let tuned = player_tuning.scale_ammo_store(scaled, true);
                *capacity.ammunition_mut(slot) = tuned;
                *runtime.ammunition_mut(slot) = tuned;
            }
        }
    }
    let selected = ground
        .weapons
        .first()
        .map(|weapon| weapon.slot)
        .unwrap_or(cg_core::WeaponSlot::Artillery);
    (runtime, capacity, selected)
}

/// Build the deterministic mission `Sim` and its spawn metadata from an
/// asset source plus explicit options. This is the single construction
/// implementation shared by the interactive client and the dedicated
/// server; see the crate docs for the equivalence contract.
pub fn build_mission(
    assets: &mut dyn AssetSource,
    stem: &str,
    options: &MissionBuildOptions,
) -> Result<MissionBuild, String> {
    let (terrain, palette, mission) =
        world::load_mission_and_terrain(assets, stem).ok_or_else(|| format!("{stem}: mission/terrain load failed"))?;
    let scale = world::elev_scale(terrain.scale_bits() as i32);
    let terrain = Rc::new(terrain);

    let mut sim = Sim::new();
    // Multiplayer hosts raise the oracle active-player count before POS
    // loading - the spawn path below reads it to place the extra player
    // helicopters and the oracle's multiplayer WING branches key off it.
    sim.active_player_count = options.player_count as u32;
    // `--collisions-off` analogue: collision damage and object-impact
    // response are disabled for testing.
    if !options.collisions_enabled {
        sim.collisions_enabled = false;
    }
    sim.enhanced_rockets = options.enhanced_rockets;
    sim.enhanced_cannon = options.enhanced_cannon;
    sim.enhanced_hellfires = options.enhanced_hellfires;
    // The player platform must be installed before player spawn: the
    // spawn path reads it for hull, behavior, collision, and contact
    // placement. The legacy airframe lane remains the aircraft-only
    // compatibility view consumed by unchanged helicopter systems.
    let local_platform = workspace_platform(options);
    sim.player_platform = local_platform;
    sim.player_vehicle = local_platform.aircraft_or_comanche();
    sim.tuning = options.gameplay_tuning.clone().unwrap_or_default();

    if let Some(mission) = mission.as_ref() {
        sim.wind_segments = mission.wind_segments.clone();
        // Mission-header stores are the oracle defaults. A menu-launched
        // mission carries the preflight screen's byte lanes forward and
        // overwrites rockets/Stingers/Hellfires plus Show EFAMS here, before
        // POS/object initialization (oracle mission-load copy at 00436930).
        let (mission_rockets, mission_stingers, mission_hellfires, show_efams) =
            world::effective_mission_stores(&mission.header, options.preflight_stores);
        // Aircraft-authored ordnance packages are starting-loadout content:
        // they replace only the three finite ordnance lanes when no player
        // preflight selection exists and the mission has not locked its
        // authored loadout. Cannon, artillery, Sidewinders, wingmen, and the
        // EFAMS boundary keep their mission semantics. The workspace lane
        // uses the local airframe here; multiplayer lanes are normalized to
        // their own airframes after lane initialization below.
        let aircraft_ordnance = aircraft_starting_ordnance(
            mission.header.fixed_loadout_suppression,
            options.preflight_stores,
            options.vehicle,
        );
        let (rockets, stingers, hellfires): (i64, i64, i64) = aircraft_ordnance
            .map(|default| (default.rockets, default.stingers, default.hellfires))
            .unwrap_or((
                i64::from(mission_rockets),
                i64::from(mission_stingers),
                i64::from(mission_hellfires),
            ));
        // Show EFAMS - EFAMS Hellfires bypass the stores-rail gate and use
        // the external part-18 attachments. The player airframe must be
        // capable of carrying the external rails; the mission baseline for
        // NPC (wingman) logic is unaffected since wingmen fly the stock
        // airframe.
        sim.efams = show_efams
            && local_platform
                .aircraft()
                .map(|aircraft| aircraft.efams_capable)
                .unwrap_or(false);
        sim.mission_efams = show_efams;
        // Mission-header copilot byte DAT_00436222 - zero enables the
        // copilot voice reports; nonzero suppresses them.
        sim.copilot_byte = mission.header.copilot_byte;
        sim.player_theater = cg_mission::Theater::from_camo(&mission.header.terrain_camo)
            .unwrap_or(cg_mission::Theater::Green);
        // Lobby `ammo_multiplier` rescales the mission-table source counts
        // before the dword/u8 split below, so every peer's runtime cells
        // truncate exactly like an unmodified loadout.
        let ammo_scale = |count: i64| -> i64 {
            (count as f64 * options.ammo_multiplier)
                .round()
                .max(0.0) as i64
        };
        // The mission table keeps full dword counts for selection and FARP
        // caps. Player control command 2 copies only cannon as a dword; all
        // expendable non-cannon runtime cells are one byte truncations.
        // Mission headers predate the clean-room coax class: helicopter
        // loadouts never carry it, so both lanes seed zero. Ground platforms
        // overwrite every lane from the roster weapon table in
        // `ground_stores` below.
        sim.weapon_capacity = cg_core::WeaponStores {
            cannon: ammo_scale(mission.header.cannon_rounds as i64),
            rockets: ammo_scale(rockets as i64),
            stingers: ammo_scale(stingers as i64),
            hellfires: ammo_scale(hellfires as i64),
            artillery: ammo_scale(mission.header.artillery as i64),
            wingmen: mission.header.wingmen as i64,
            sidewinders: ammo_scale(mission.header.sidewinders as i64),
            coax: 0,
        };
        sim.weapons = cg_core::WeaponStores {
            cannon: ammo_scale(mission.header.cannon_rounds as i64),
            rockets: ammo_scale(rockets as i64) as u8 as i64,
            stingers: ammo_scale(stingers as i64) as u8 as i64,
            hellfires: ammo_scale(hellfires as i64) as u8 as i64,
            artillery: ammo_scale(mission.header.artillery as i64) as u8 as i64,
            wingmen: mission.header.wingmen as i64,
            sidewinders: ammo_scale(mission.header.sidewinders as i64) as u8 as i64,
            coax: 0,
        };
        // The remaining lobby modifiers live inside the sim: damage scales
        // and `invulnerable_players` scale hull pulses at the damage bodies,
        // `infinite_ammo` freezes the store decrements. Identical on every
        // peer, so digests stay aligned.
        sim.modifiers = options.sim_modifiers.clone();
        // The player group's finite-ammo percent scales the mission loadout
        // once at construction - after the lobby `ammo_multiplier` so both
        // deterministic factors compose. Byte-semantic lanes saturate at
        // 255; the cannon dword and the wingman count are untouched by the
        // byte clamp (wingmen are not ammunition and stay stock).
        let player_tuning = sim.tuning.player;
        if !player_tuning.is_stock() {
            let scale_stores = |stores: &mut cg_core::WeaponStores| {
                stores.cannon = player_tuning.scale_ammo_store(stores.cannon, false);
                stores.rockets = player_tuning.scale_ammo_store(stores.rockets, true);
                stores.stingers = player_tuning.scale_ammo_store(stores.stingers, true);
                stores.hellfires = player_tuning.scale_ammo_store(stores.hellfires, true);
                stores.artillery = player_tuning.scale_ammo_store(stores.artillery, true);
                stores.sidewinders = player_tuning.scale_ammo_store(stores.sidewinders, true);
            };
            scale_stores(&mut sim.weapon_capacity);
            scale_stores(&mut sim.weapons);
        }
        // Airframe store caps clamp after every other scaling factor so the
        // aircraft limit is the final word on both the runtime cells and the
        // FARP rearm capacities.
        if let Some(caps) = local_platform.aircraft().and_then(|aircraft| aircraft.store_caps) {
            sim.weapon_capacity.apply_store_caps(&caps);
            sim.weapons.apply_store_caps(&caps);
        }
        // The mission header's cannon count is authored for the oracle
        // Comanche. An airframe default replaces that source count, then
        // receives exactly the same multiplier/tuning/cap pipeline.
        let local_aircraft = local_platform.aircraft_or_comanche();
        let base_cannon_rounds = local_aircraft
            .default_cannon_rounds
            .unwrap_or(i64::from(mission.header.cannon_rounds));
        let cannon_rounds = airframe_cannon_rounds(
            base_cannon_rounds,
            options.ammo_multiplier,
            player_tuning,
            local_aircraft,
        );
        sim.weapon_capacity.cannon = cannon_rounds;
        sim.weapons.cannon = cannon_rounds;
        // Oracle init `004acd60`: initial selection is the first nonzero
        // mission-loadout availability dword in cannon→rockets→Stinger→Hellfire
        // order, even when that dword's low-byte runtime pool truncated to zero.
        // An airframe-disabled class is never a valid initial selection even
        // when the mission stocks it; the scan advances in the same fixed
        // order past it.
        sim.selected_weapon = sim
            .weapon_capacity
            .oracle_initial_selection_for_vehicle(local_aircraft.disabled_weapons);
        // Script waypoint coordinates are whole-cell torus values,
        // converted exactly as the oracle parser does: <<19 into
        // object-position units (position-units-spec). Trigger distance
        // operands are object-position units too; every distance
        // evaluation in the sim compares raw positions in the one shared
        // unit system.
        sim.player_waypoints = mission
            .waypoints
            .iter()
            .map(|waypoint| world::mission_waypoint_host_position(waypoint.x, waypoint.y))
            .collect();
        sim.npc_waypoints = mission
            .npc_waypoints
            .iter()
            .map(|(letter, points)| {
                (
                    *letter,
                    points
                        .iter()
                        .map(|(x, z)| world::mission_waypoint_host_position(*x, *z))
                        .collect(),
                )
            })
            .collect();
    }

    if let Some(ground) = local_platform.ground() {
        let (weapons, capacity, selected) = ground_stores(
            ground,
            options.ammo_multiplier,
            sim.tuning.player,
            options.preflight_stores,
        );
        sim.weapons = weapons;
        sim.weapon_capacity = capacity;
        sim.selected_weapon = selected;
    }

    // Mission placements load before the player: STARTPOS records are
    // editor placeholders consumed by the later player spawn, matching the
    // oracle's two-stage placement flow.
    let spawns = spawn::spawn_mission_objects(assets, stem, mission.as_ref(), &mut sim, &terrain);
    let slot_platforms: Vec<cg_core::PlayerPlatform> = (0..options.player_count)
        .map(|slot| slot_platform(options, slot))
        .collect();
    let players = player::spawn_player_objects(
        assets,
        mission.as_ref(),
        &mut sim,
        &terrain,
        &spawns.startpos,
        options.player_count,
        options.local_slot,
        options.install_player_lanes,
        scale,
        &slot_platforms,
    );

    // Multiplayer lanes begin as copies of the workspace loadout. Mixed
    // platform selection makes that insufficient: every lane re-resolves
    // its own aircraft cannon default or ground weapon table through the
    // deterministic construction chain. Unlocked non-preflight aircraft
    // construction normalizes the rocket/Stinger/Hellfire lanes the same
    // way, which also undoes leakage from the local airframe's workspace
    // default into other roster lanes.
    for slot in 0..sim.player_slots.len() {
        match sim.player_slots[slot].platform {
            cg_core::PlayerPlatform::Aircraft(vehicle) => {
                if let Some(mission) = mission.as_ref() {
                    let base_rounds = vehicle
                        .default_cannon_rounds
                        .unwrap_or(i64::from(mission.header.cannon_rounds));
                    let rounds = airframe_cannon_rounds(
                        base_rounds,
                        options.ammo_multiplier,
                        sim.tuning.player,
                        vehicle,
                    );
                    sim.set_player_slot_cannon_rounds(slot, rounds);
                    let use_aircraft_starting_ordnance = options.preflight_stores.is_none()
                        && mission.header.fixed_loadout_suppression as u8 == 0;
                    if use_aircraft_starting_ordnance {
                        sim.set_player_slot_ordnance_counts(
                            slot,
                            lane_starting_ordnance(&mission.header, vehicle),
                            sim.mission_efams,
                            options.ammo_multiplier,
                        );
                    }
                }
            }
            cg_core::PlayerPlatform::Ground(ground) => {
                // Multiplayer ground lanes begin at the roster weapon
                // table. START-locked per-lane loadout bytes are not
                // available to construction; the server's post-construction
                // lane pass recomposes each ground lane through this same
                // resolver with its selection applied to the families the
                // vehicle's hardpoint fit allows.
                let (weapons, capacity, selected) =
                    ground_stores(ground, options.ammo_multiplier, sim.tuning.player, None);
                sim.set_player_slot_weapon_stores(slot, weapons, capacity, selected);
            }
        }
    }

    let sampler_terrain = terrain.clone();
    let avoidance_terrain = terrain.clone();
    let character_terrain = terrain.clone();
    sim.flight = Some(cg_core::sim::FlightServices {
        tuning: options.flight_tuning.clone(),
        sin_table: cg_core::SinTable::new(),
        // the oracle's bilinear world-unit sampler (flight spec §7) -
        // nearest-cell sampling is wrong physics on slopes
        // The flight model's centre/contact probe is the oracle's direct terrain-cell
        // reader, not the bilinear rendering sampler.
        terrain_height: Box::new(move |x: i32, z: i32| sampler_terrain.direct_height_world(x, z)),
        // Terrain character lane: bytes >= 0xf0 are water/unlandable special
        // cells. Unlike the packed height probe, the oracle character-byte
        // reads use the truncating cell coordinate with no half-cell rounding.
        terrain_character: Some(Box::new(move |x: i32, z: i32| {
            terrain_character_world(&character_terrain, x, z)
        })),
    });
    sim.terrain_avoidance_height = Some(Box::new(move |x: i32, z: i32| {
        avoidance_terrain.avoidance_height_world(x, z)
    }));
    let contact_terrain = terrain.clone();
    sim.ground_contact_height = Some(Box::new(move |x: i32, z: i32| {
        contact_terrain.height_world(x, z)
    }));

    if let Some(mission) = mission.as_ref() {
        // trigger_compile_all performs exactly two passes over one continuous
        // rule ordinal stream: the mission's first trigger section, then the
        // executable's built-in wingman/alert stream at 00462c1d. Later
        // IF-led mission sections are unreachable oracle data, not additional
        // trigger passes.
        let (rules, mission_rule_count) = world::compile_mission_trigger_rules(mission);
        // The persistent pre-WIN objective-table compiler state is derived
        // from mission actions only. Embedded PLAY/SQUAK actions must not
        // consume those lanes before radar seed construction.
        let radar_objective_seeds =
            world::compile_radar_objective_seeds(&rules[..mission_rule_count], &sim);
        // The seed table is also the initial value of the oracle's mutable
        // objective lanes. Kill bookkeeping decrements those lanes in cg-core.
        sim.install_objective_lanes(radar_objective_seeds);
        if !rules.is_empty() {
            let mut runtime = cg_mission::TriggerRuntime::new(rules);
            // Measure every PLAY asset once at build time so the trigger
            // runtime can write the deterministic voice-serialization
            // deadline at emission. This is the only voice-clock input
            // available to hosts without an audio output path (dedicated
            // servers); interactive hosts additionally report wall-clock
            // mixer state on top of the same deadlines.
            let mut durations = std::collections::HashMap::new();
            for rule in &runtime.rules {
                for action in &rule.actions {
                    // Every verb that emits through the serialized trigger
                    // voice channel: PLAY directly, PEND at its fire phase,
                    // SQUA on its cooldown repeat.
                    let asset = match action {
                        cg_mission::Verb::Play { asset }
                        | cg_mission::Verb::Squa { asset, .. }
                        | cg_mission::Verb::Pend { asset, .. } => asset,
                        _ => continue,
                    };
                    if durations.contains_key(&asset.0) {
                        continue;
                    }
                    if let Ok(Some(bytes)) = assets.extract(&asset.as_str_lossy()) {
                        if let Some(ticks) = cg_asset::duration_ticks(&bytes) {
                            durations.insert(asset.0, ticks);
                        }
                    }
                }
            }
            runtime.install_sound_durations(durations);
            sim.triggers = Some(runtime);
        }
    }

    Ok(MissionBuild {
        sim,
        terrain,
        palette,
        mission,
        spawns,
        player_object_ids: players.object_ids,
        player_collision: players.collision,
        player_objtype: players.objtype,
        player_slot_objtypes: players.slot_objtypes,
        player_slot_collisions: players.slot_collisions,
        stem: stem.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cannon_cap_vehicle(cap: i64) -> cg_core::VehicleProfile {
        cg_core::VehicleProfile {
            store_caps: Some(cg_core::WeaponStores {
                cannon: cap,
                rockets: i64::MAX,
                stingers: i64::MAX,
                hellfires: i64::MAX,
                artillery: i64::MAX,
                wingmen: i64::MAX,
                sidewinders: i64::MAX,
                coax: i64::MAX,
            }),
            ..cg_core::VehicleProfile::COMANCHE
        }
    }

    #[test]
    fn airframe_cannon_rounds_scale_tune_and_cap_in_construction_order() {
        let mut tuning = cg_core::sim::GroupTuning::stock();
        tuning.ammo_percent = 150;
        assert_eq!(
            airframe_cannon_rounds(1000, 1.5, tuning, cannon_cap_vehicle(2500)),
            2250,
            "lobby scaling composes before player ammo tuning"
        );
        assert_eq!(
            airframe_cannon_rounds(1000, 1.5, tuning, cannon_cap_vehicle(2000)),
            2000,
            "the airframe cap is the final word"
        );
    }

    #[test]
    fn aircraft_starting_ordnance_yields_to_manual_and_fixed_loadouts() {
        let default = cg_core::OrdnanceLoadout {
            rockets: 64,
            stingers: 0,
            hellfires: 8,
        };
        let vehicle = cg_core::VehicleProfile {
            default_ordnance_loadout: Some(default),
            ..cg_core::VehicleProfile::COMANCHE
        };
        assert_eq!(aircraft_starting_ordnance(0, None, vehicle), Some(default));
        assert_eq!(
            aircraft_starting_ordnance(
                0,
                Some(cg_mission::LoadoutStores {
                    rockets: 4,
                    stingers: 0,
                    hellfires: 2,
                    show_efams: false,
                }),
                vehicle,
            ),
            None,
            "manual preflight bytes are the pilot's explicit selection"
        );
        assert_eq!(
            aircraft_starting_ordnance(1, None, vehicle),
            None,
            "fixed-loadout missions keep their authored stores"
        );
        assert_eq!(
            aircraft_starting_ordnance(0, None, cg_core::VehicleProfile::COMANCHE),
            None,
            "the oracle airframe has no host-authored ordnance override"
        );
    }

    #[test]
    fn terrain_character_probe_truncates_where_direct_height_rounds() {
        let elevations = vec![1u8; 16];
        let colors = vec![0u8; 16];
        let mut characters = vec![0u8; 16];
        characters[1] = 0xf0;
        let terrain = Terrain::from_oracle_maps(4, &elevations, &colors, &characters, 20);
        let before_centre = (1 << 19) - 1;

        assert_eq!(
            terrain.direct_height_world(before_centre, 0),
            terrain.sample_cell(1, 0, 0).direct_height(),
            "the packed-height reader rounds the half-cell boundary to the eastern cell"
        );
        assert_eq!(
            terrain_character_world(&terrain, before_centre, 0),
            0,
            "the oracle character-byte lane still reads the truncating western cell"
        );
        assert_eq!(terrain_character_world(&terrain, 1 << 19, 0), 0xf0);
    }

    const TEST_GROUND_WEAPONS: &[cg_core::GroundWeaponProfile] = &[
        cg_core::GroundWeaponProfile {
            slot: cg_core::WeaponSlot::Cannon,
            discharge: cg_core::GroundDischargeKind::Gun1,
            gun_class: Some(cg_core::GroundCannonClass::Medium),
            damage: cg_core::GroundWeaponDamage::TRACER,
            cadence_ticks: 5,
            capacity: 300,
            mounts: &[],
            muzzle_velocity: 873_810,
        },
        cg_core::GroundWeaponProfile {
            slot: cg_core::WeaponSlot::Rockets,
            discharge: cg_core::GroundDischargeKind::Gun3,
            gun_class: None,
            damage: cg_core::GroundWeaponDamage::ROCKET,
            cadence_ticks: 8,
            capacity: 8,
            mounts: &[],
            muzzle_velocity: 873_810,
        },
        cg_core::GroundWeaponProfile {
            slot: cg_core::WeaponSlot::Stingers,
            discharge: cg_core::GroundDischargeKind::Gun3Guided,
            gun_class: None,
            damage: cg_core::GroundWeaponDamage::GUIDED_MISSILE,
            cadence_ticks: 56,
            capacity: 4,
            mounts: &[],
            muzzle_velocity: 873_810,
        },
    ];

    fn test_ground_profile(loadout: Option<cg_core::GroundLoadoutProfile>) -> cg_core::GroundVehicleProfile {
        cg_core::GroundVehicleProfile {
            model_asset: "TEST.AI",
            dead_model_asset: "DEADTEST.AI",
            move_verb: "WGUN",
            chassis: cg_core::GroundChassisKind::Wheeled,
            hull_override: None,
            drive: cg_core::GroundDriveProfile {
                max_forward_speed: 100,
                max_reverse_speed: 30,
                acceleration: 1,
                brake_deceleration: 1,
                coast_deceleration: 1,
                steering_rate: 1,
                steering_angle_limit: 1,
                pivot_steering: false,
                invert_reverse_steering: true,
            },
            turret: None,
            scan: cg_core::GroundScanProfile::STANDARD,
            weapons: TEST_GROUND_WEAPONS,
            collision_damage_scale: cg_core::FIXED_ONE,
            camera_height: 0,
            camera_forward: 0,
            camera_eye_lift: None,
            chase_distance: 0,
            max_zoom_x100: 400,
            loadout,
        }
    }

    fn stores_bytes(rockets: u8, stingers: u8) -> cg_mission::LoadoutStores {
        cg_mission::LoadoutStores {
            rockets,
            stingers,
            hellfires: 0,
            show_efams: false,
        }
    }

    #[test]
    fn ground_loadout_preflight_bytes_override_allowed_lanes() {
        let profile = test_ground_profile(Some(cg_core::GroundLoadoutProfile {
            hardpoints: 4,
            rockets_allowed: true,
            stingers_allowed: true,
            hellfires_allowed: false,
        }));
        let tuning = cg_core::sim::GroupTuning::stock();
        // No preflight: the roster table is the whole fit.
        let (runtime, _, _) = ground_stores(profile, 1.0, tuning, None);
        assert_eq!(runtime.rockets, 8);
        assert_eq!(runtime.stingers, 4);
        // Player fit - all four hardpoints rocket pods: the byte counts
        // replace the roster capacities exactly.
        let (runtime, capacity, _) = ground_stores(profile, 1.0, tuning, Some(stores_bytes(16, 0)));
        assert_eq!(runtime.rockets, 16);
        assert_eq!(runtime.stingers, 0);
        assert_eq!(capacity.rockets, 16, "rearm capacity follows the fit");
        // Cannon lanes are never loadout business.
        assert_eq!(runtime.cannon, 300);
    }

    #[test]
    fn ground_loadout_disallowed_family_bytes_stay_roster_fixed() {
        let profile = test_ground_profile(Some(cg_core::GroundLoadoutProfile {
            hardpoints: 8,
            rockets_allowed: false,
            stingers_allowed: true,
            hellfires_allowed: false,
        }));
        let tuning = cg_core::sim::GroupTuning::stock();
        // A tampered rocket byte cannot arm a stinger-only carrier; the
        // stinger lane still follows the fit.
        let (runtime, _, _) = ground_stores(profile, 1.0, tuning, Some(stores_bytes(16, 12)));
        assert_eq!(runtime.rockets, 8, "disallowed family keeps the roster count");
        assert_eq!(runtime.stingers, 12);
    }

    #[test]
    fn ground_without_loadout_ignores_preflight_bytes() {
        let profile = test_ground_profile(None);
        let tuning = cg_core::sim::GroupTuning::stock();
        let (runtime, _, _) = ground_stores(profile, 1.0, tuning, Some(stores_bytes(16, 16)));
        assert_eq!(runtime.rockets, 8);
        assert_eq!(runtime.stingers, 4);
    }
}
