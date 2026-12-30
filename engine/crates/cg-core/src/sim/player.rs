//! Multiplayer player lanes: the per-slot workspace snapshot/restore pair
//! and the oracle respawn initializer (`00437eac`/`00437d6a`). These are
//! the live server-simulation lanes `step_multiplayer` swaps through; the
//! oracle provenance comments are load-bearing and must survive extraction.

use super::*;

/// One multiplayer player lane - the oracle's per-player object
/// slot's full control/targeting/weapon workspace. The oracle keeps these
/// fields in per-object lanes (`DAT_0046ed80` records, CURRENT/TARGET
/// links, TM memory, signature cells, stores-rail state); this struct is
/// their independent-Rust analogue. `Sim` stores lanes for every active
/// network slot here and swaps the active lane into the ordinary `self`
/// fields while that slot's turn runs, so all existing player-path code
/// operates on whichever slot is live without signature changes.
///
/// The lane is empty in single-player and `.REC` replay runs: `self`'s
/// per-player fields are the authoritative lane then. It is populated for
/// every slot `0..active_player_count` by `init_player_slots` - including
/// the local slot, so `digest` can hash slot-ordered lane state instead of
/// the local-identity workspace.
#[derive(Debug, Clone)]
pub struct PlayerSlotState {
    /// The player helicopter object handle for this slot. The oracle
    /// reserves object slots 0..10 for player aircraft; each lane binds one
    /// spawned articulated Comanche there.
    pub object: Option<ObjectId>,
    /// This slot's packed control record - the bytes last received for the
    /// slot this tick, mutated in place by consumers exactly as the
    /// single-player latch is (actuator one-shots, end-mission byte clears).
    pub control_record: Option<crate::replay::OracleControlFrame>,
    /// Per-slot weapon/ammunition stores and selected class.
    pub weapons: WeaponStores,
    /// Per-slot untruncated loadout counts used as FARP service caps.
    pub weapon_capacity: WeaponStores,
    pub selected_weapon: WeaponSlot,
    /// Per-slot target lock lane (oracle CURRENT/PREVIOUS links).
    pub current_target: Option<ObjectId>,
    pub previous_target: Option<ObjectId>,
    /// Per-slot TM control-bit state and queued Enter scan count.
    pub tm_memory_mode: bool,
    pub tm_priority_mode: bool,
    pub tm_memory_scan_pending: bool,
    pub queued_target_scans: u32,
    /// Per-slot queued W waypoint-cycle count (semantic-input lane; packed
    /// frames carry the same count in control-record byte5 instead).
    pub queued_waypoint_cycles: u8,
    /// Per-slot active player-route cursor (oracle `DAT_004aa320[obj]`).
    /// Manual W cycling and capture progression advance only this lane.
    pub active_waypoint: usize,
    /// Per-slot six-entry target memory and owner tracking cache.
    pub target_memory: TargetMemory,
    pub owner_target_tracking: OwnerTargetTracking,
    /// Per-slot fire quantum accumulator (oracle DAT_0046ed84 low nibble).
    pub fire_quanta: u32,
    /// Per-slot signature cells (cannon noise byte, suppression countdown).
    pub cannon_signature_timer: u8,
    pub signature_suppression_countdown: u32,
    pub signature_suppression_pending: bool,
    /// Per-slot EFAMS loadout boundary. Multiplayer pilots may choose
    /// different external stores; the active lane is swapped into
    /// `Sim::efams` for player fire/detection paths while NPC logic uses
    /// the mission-level `mission_efams` baseline.
    pub efams: bool,
    /// Per-slot stores bay/rail animation state.
    pub stores_rail: u32,
    pub rail_animating: bool,
    pub rail_reversing: bool,
    pub pending_hardpoint: Option<WeaponSlot>,
    /// Per-slot hardpoint alternation counter - the mod-N generalization
    /// of the oracle parity bit, cycled by the airframe's hardpoint count.
    pub hardpoint_counter: u32,
    /// Per-slot airframe profile. Multiplayer pilots may fly different
    /// helicopters; the active lane is swapped into `Sim::player_vehicle`
    /// for the slot's turn so every player-path consumer (flight
    /// integration, detection signature, fire control, stores handling)
    /// operates on that slot's airframe unchanged.
    pub vehicle: crate::vehicle::VehicleProfile,
    /// Full player platform selection. Aircraft lanes carry the same
    /// airframe as `vehicle`; ground lanes keep `vehicle` at the stock
    /// compatibility profile while their deterministic drive/turret data
    /// lives here. Like `vehicle`, this static construction input is not
    /// part of the digest schema.
    pub platform: crate::vehicle::PlayerPlatform,
}

/// One oracle STARTPOS/EDIT registration resolved into a full player
/// spawn pose. Oracle respawn initializer `00437eac` selects among the
/// `DAT_00438374` start table and `00437d6a` re-seats the dead player
/// object on the chosen marker's transform; the host resolves each
/// marker's terrain contact pose once at mission setup so the sim-side
/// primitive stays deterministic and digest-stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpRespawnPoint {
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
}

impl Sim {
    /// Snapshot `self`'s per-player workspace into a slot lane. The
    /// workspace fields are the local lane in single-player and the
    /// swapped-in active lane inside `step_multiplayer` - either way this
    /// captures whichever player lane is currently installed.
    pub(in crate::sim) fn capture_player_lane(&self) -> PlayerSlotState {
        PlayerSlotState {
            object: self.player,
            control_record: self.oracle_control_record,
            weapons: self.weapons,
            weapon_capacity: self.weapon_capacity,
            selected_weapon: self.selected_weapon,
            current_target: self.current_target,
            previous_target: self.previous_target,
            tm_memory_mode: self.tm_memory_mode,
            tm_priority_mode: self.tm_priority_mode,
            tm_memory_scan_pending: self.tm_memory_scan_pending,
            queued_target_scans: self.queued_target_scans,
            queued_waypoint_cycles: self.queued_waypoint_cycles,
            active_waypoint: self.active_waypoint,
            target_memory: self.target_memory.clone(),
            owner_target_tracking: self.owner_target_tracking,
            fire_quanta: self.fire_quanta,
            cannon_signature_timer: self.cannon_signature_timer,
            signature_suppression_countdown: self.signature_suppression_countdown,
            signature_suppression_pending: self.signature_suppression_pending,
            efams: self.efams,
            stores_rail: self.stores_rail,
            rail_animating: self.rail_animating,
            rail_reversing: self.rail_reversing,
            pending_hardpoint: self.pending_hardpoint,
            hardpoint_counter: self.hardpoint_counter,
            vehicle: self.player_vehicle,
            platform: self.player_platform,
        }
    }

    /// Install one slot lane into `self`'s per-player workspace. After the
    /// install every existing player-path consumer (`update_cannon_fire_control`,
    /// `run_player_object_scan_turn`, detection-radius rewrite, FARP service)
    /// operates on that slot unchanged.
    pub(in crate::sim) fn install_player_lane(&mut self, lane: &PlayerSlotState) {
        self.player = lane.object;
        self.oracle_control_record = lane.control_record;
        self.weapons = lane.weapons;
        self.weapon_capacity = lane.weapon_capacity;
        self.selected_weapon = lane.selected_weapon;
        self.current_target = lane.current_target;
        self.previous_target = lane.previous_target;
        self.tm_memory_mode = lane.tm_memory_mode;
        self.tm_priority_mode = lane.tm_priority_mode;
        self.tm_memory_scan_pending = lane.tm_memory_scan_pending;
        self.queued_target_scans = lane.queued_target_scans;
        self.queued_waypoint_cycles = lane.queued_waypoint_cycles;
        self.active_waypoint = lane.active_waypoint;
        self.target_memory = lane.target_memory.clone();
        self.owner_target_tracking = lane.owner_target_tracking;
        self.fire_quanta = lane.fire_quanta;
        self.cannon_signature_timer = lane.cannon_signature_timer;
        self.signature_suppression_countdown = lane.signature_suppression_countdown;
        self.signature_suppression_pending = lane.signature_suppression_pending;
        self.efams = lane.efams;
        self.stores_rail = lane.stores_rail;
        self.rail_animating = lane.rail_animating;
        self.rail_reversing = lane.rail_reversing;
        self.pending_hardpoint = lane.pending_hardpoint;
        self.hardpoint_counter = lane.hardpoint_counter;
        self.player_vehicle = lane.vehicle;
        self.player_platform = lane.platform;
    }

    /// Initialize the multiplayer player lanes. `objects` are the spawned
    /// player helicopter handles in server slot order - the oracle reserves
    /// object slots 0..10 for player aircraft - and `local_slot` selects
    /// which lane `self.player`/the workspace fields represent for the
    /// host's camera and HUD. Every lane starts from the same post-setup
    /// player state (mission loadout, targeting defaults) the single-player
    /// initializer produced.
    pub fn init_player_slots(&mut self, objects: &[ObjectId], local_slot: usize) {
        assert!(!objects.is_empty(), "multiplayer requires at least one player object");
        assert!(objects.len() <= 10, "the oracle player lane is object slots 0..10");
        assert!(local_slot < objects.len(), "local slot must index a spawned player object");
        self.active_player_count = objects.len() as u32;
        self.local_player_slot = local_slot as u32;
        self.player = Some(objects[local_slot]);
        self.player_slots = objects
            .iter()
            .map(|&id| {
                let mut lane = self.capture_player_lane();
                lane.object = Some(id);
                lane
            })
            .collect();
        self.player_landing_cues = vec![None; objects.len()];
        self.player_rearm_service_pulses = vec![false; objects.len()];
        // Respawn restores each slot's clean post-setup lane - loadout
        // stores, targeting defaults, and rail state - exactly as the
        // oracle respawn initializer reloads the mission's initial
        // DAT_0042e1d0..e8 store scratch. The object flags snapshot keeps
        // the live low flags byte available for slots without a
        // destruction registration.
        self.player_slot_spawn_lanes = self.player_slots.clone();
        self.player_slot_spawn_flags = objects
            .iter()
            .map(|&id| self.objects.get(id).map(|object| object.flags).unwrap_or(0))
            .collect();
    }

    /// Apply one multiplayer pilot's preflight finite stores after lane
    /// initialization and before tick 0. Cannon/artillery/wingman lanes keep
    /// their mission/tuning values; the three preflight byte lanes and the
    /// EFAMS boundary become slot-local state and part of the respawn lane
    /// snapshot, so every peer reconstructs the same loadout after death.
    pub fn set_player_slot_loadout(
        &mut self,
        slot: usize,
        stores: cg_mission::LoadoutStores,
        ammo_multiplier: f64,
    ) -> bool {
        self.set_player_slot_ordnance_counts(
            slot,
            crate::weapons::OrdnanceLoadout {
                rockets: i64::from(stores.rockets),
                stingers: i64::from(stores.stingers),
                hellfires: i64::from(stores.hellfires),
            },
            stores.show_efams,
            ammo_multiplier,
        )
    }

    /// Apply full-width rocket/Stinger/Hellfire source counts to one lane
    /// through the same deterministic pipeline as preflight stores: lobby
    /// ammunition scaling, the oracle capacity/runtime byte split, player
    /// finite-ammo tuning, airframe caps, respawn snapshot, and local-lane
    /// installation. Mission construction uses this for aircraft-authored
    /// defaults whose source counts are not limited to the preflight byte.
    pub fn set_player_slot_ordnance_counts(
        &mut self,
        slot: usize,
        stores: crate::weapons::OrdnanceLoadout,
        show_efams: bool,
        ammo_multiplier: f64,
    ) -> bool {
        let player_tuning = self.tuning.player;
        let Some(lane) = self.player_slots.get_mut(slot) else {
            return false;
        };
        // Match mission construction exactly: the lobby multiplier rescales
        // the source lanes before player tuning, the dword capacity lanes
        // retain the full product, and the runtime expendable cells are byte
        // truncations of those capacities.
        let ammo_scale = |count: i64| -> i64 {
            (count as f64 * ammo_multiplier).round().max(0.0) as i64
        };
        let mut capacity = [
            ammo_scale(stores.rockets),
            ammo_scale(stores.stingers),
            ammo_scale(stores.hellfires),
        ];
        let mut runtime = [
            capacity[0] as u8 as i64,
            capacity[1] as u8 as i64,
            capacity[2] as u8 as i64,
        ];
        if !player_tuning.is_stock() {
            for index in 0..capacity.len() {
                capacity[index] = player_tuning.scale_ammo_store(capacity[index], true);
                runtime[index] = player_tuning.scale_ammo_store(runtime[index], true);
            }
        }
        lane.weapon_capacity.rockets = capacity[0];
        lane.weapon_capacity.stingers = capacity[1];
        lane.weapon_capacity.hellfires = capacity[2];
        lane.weapons.rockets = runtime[0];
        lane.weapons.stingers = runtime[1];
        lane.weapons.hellfires = runtime[2];
        // Airframe limits bind per-slot exactly like the single-player
        // construction clamp: no EFAMS boundary for incapable airframes,
        // and the profile's store caps clamp every expendable lane. The
        // lane's own vehicle governs - multiplayer pilots fly different
        // airframes, so the workspace profile must not leak across slots.
        lane.efams = show_efams && lane.vehicle.efams_capable;
        if let Some(caps) = lane.vehicle.store_caps {
            lane.weapons.apply_store_caps(&caps);
            lane.weapon_capacity.apply_store_caps(&caps);
        }
        lane.selected_weapon = lane
            .weapon_capacity
            .oracle_initial_selection_for_vehicle(lane.vehicle.disabled_weapons);
        if let Some(spawn_lane) = self.player_slot_spawn_lanes.get_mut(slot) {
            *spawn_lane = self.player_slots[slot].clone();
        }
        if slot == self.local_player_slot as usize {
            let lane = self.player_slots[slot].clone();
            self.install_player_lane(&lane);
        }
        true
    }

    /// Replace one multiplayer pilot's construction-time cannon load. This
    /// is the lane-local half of an airframe-authored default cannon count:
    /// mission construction computes the scaled/capped value, while this
    /// primitive installs it in the live lane and the respawn snapshot so
    /// every peer reproduces the same post-death loadout.
    pub fn set_player_slot_cannon_rounds(&mut self, slot: usize, rounds: i64) -> bool {
        let Some(lane) = self.player_slots.get_mut(slot) else {
            return false;
        };
        lane.weapon_capacity.cannon = rounds;
        lane.weapons.cannon = rounds;
        lane.selected_weapon = lane
            .weapon_capacity
            .oracle_initial_selection_for_vehicle(lane.vehicle.disabled_weapons);
        if let Some(spawn_lane) = self.player_slot_spawn_lanes.get_mut(slot) {
            spawn_lane.weapon_capacity.cannon = rounds;
            spawn_lane.weapons.cannon = rounds;
            spawn_lane.selected_weapon = lane.selected_weapon;
        }
        if slot == self.local_player_slot as usize {
            let lane = self.player_slots[slot].clone();
            self.install_player_lane(&lane);
        }
        true
    }

    /// Replace one multiplayer pilot's complete weapon stores and initial
    /// selection. This is the platform-aware construction primitive used
    /// when a ground vehicle's fixed weapon table cannot be represented as
    /// an aircraft cannon-count correction.
    pub fn set_player_slot_weapon_stores(
        &mut self,
        slot: usize,
        weapons: WeaponStores,
        weapon_capacity: WeaponStores,
        selected_weapon: WeaponSlot,
    ) -> bool {
        let Some(lane) = self.player_slots.get_mut(slot) else {
            return false;
        };
        lane.weapons = weapons;
        lane.weapon_capacity = weapon_capacity;
        lane.selected_weapon = selected_weapon;
        if let Some(spawn_lane) = self.player_slot_spawn_lanes.get_mut(slot) {
            spawn_lane.weapons = weapons;
            spawn_lane.weapon_capacity = weapon_capacity;
            spawn_lane.selected_weapon = selected_weapon;
        }
        if slot == self.local_player_slot as usize {
            let lane = self.player_slots[slot].clone();
            self.install_player_lane(&lane);
        }
        true
    }

    /// Bind one multiplayer pilot's airframe profile after lane
    /// initialization and before tick 0. The profile becomes slot-local
    /// state and part of the respawn lane snapshot, so every peer swaps
    /// the same airframe into the workspace for that slot's turn. Spawned
    /// object state (hull, collision, visual model) is fixed at spawn;
    /// this setter governs the per-tick behavior lanes.
    pub fn set_player_slot_vehicle(
        &mut self,
        slot: usize,
        vehicle: crate::vehicle::VehicleProfile,
    ) -> bool {
        let Some(lane) = self.player_slots.get_mut(slot) else {
            return false;
        };
        lane.vehicle = vehicle;
        if let Some(spawn_lane) = self.player_slot_spawn_lanes.get_mut(slot) {
            spawn_lane.vehicle = vehicle;
        }
        if slot == self.local_player_slot as usize {
            self.player_vehicle = vehicle;
        }
        true
    }

    /// Lane-resolved airframe profile for one multiplayer slot - the
    /// workspace value outside multiplayer lane operation.
    pub fn player_slot_vehicle(&self, slot: usize) -> crate::vehicle::VehicleProfile {
        self.player_slots
            .get(slot)
            .map(|lane| lane.vehicle)
            .unwrap_or(self.player_vehicle)
    }

    /// Bind one multiplayer pilot's full platform selection after lane
    /// initialization and before tick 0. Aircraft selections keep the
    /// legacy `vehicle` lane synchronized; ground selections retain the
    /// stock aircraft profile only as a compatibility value for systems
    /// that have not yet branched by platform.
    pub fn set_player_slot_platform(
        &mut self,
        slot: usize,
        platform: crate::vehicle::PlayerPlatform,
    ) -> bool {
        let Some(lane) = self.player_slots.get_mut(slot) else {
            return false;
        };
        lane.platform = platform;
        lane.vehicle = platform.aircraft_or_comanche();
        if let Some(spawn_lane) = self.player_slot_spawn_lanes.get_mut(slot) {
            spawn_lane.platform = platform;
            spawn_lane.vehicle = lane.vehicle;
        }
        if slot == self.local_player_slot as usize {
            self.player_platform = platform;
            self.player_vehicle = lane.vehicle;
        }
        true
    }

    /// Lane-resolved player platform for one multiplayer slot - the
    /// workspace value outside multiplayer lane operation.
    pub fn player_slot_platform(&self, slot: usize) -> crate::vehicle::PlayerPlatform {
        self.player_slots
            .get(slot)
            .map(|lane| lane.platform)
            .unwrap_or(self.player_platform)
    }

    /// Player-object handle for one multiplayer slot, if bound.
    pub fn player_slot_object(&self, slot: usize) -> Option<ObjectId> {
        self.player_slots.get(slot).and_then(|lane| lane.object)
    }

    /// Lane-resolved landing-support cue emitted by the current multiplayer
    /// tick. Empty outside multiplayer lane operation or when that pilot is
    /// not above a landable support object.
    pub fn player_slot_landing_cue(&self, slot: usize) -> Option<LandingCue> {
        self.player_landing_cues.get(slot).copied().flatten()
    }

    /// Lane-resolved FARP service pulse emitted by the current multiplayer
    /// tick. This is presentation output only; authoritative ammunition
    /// state lives in the lane weapon stores.
    pub fn player_slot_rearm_service_pulse(&self, slot: usize) -> bool {
        self.player_rearm_service_pulses.get(slot).copied().unwrap_or(false)
    }

    /// Oracle respawn point selection `00437eac`. Iterates the STARTPOS
    /// table and keeps the candidate whose distance to its NEAREST other
    /// player is largest - the maximin "farthest from all live players"
    /// rule. The per-pair metric is the oracle's octagonal-free form
    /// `max(|dx|,|dz|) + min(|dx|,|dz|) >> 1` on wrapped dword deltas, and
    /// ties resolve to the lowest table index exactly like the oracle's
    /// reversed scan with a `<=` replacement. Returns the index into
    /// `mp_respawn_points`, or `None` when no candidate exists.
    pub fn mp_respawn_point_select(&self, slot: usize) -> Option<usize> {
        let dead_index = self.player_slots.get(slot)?.object?.index;
        let mut best: Option<(u32, usize)> = None;
        for (point_index, point) in self.mp_respawn_points.iter().enumerate() {
            // uVar10 analogue: the candidate's minimum distance to any
            // other player slot's object. The oracle reads every active
            // player lane's position regardless of that player's hull -
            // a still-dead slot still occupies its world position.
            let mut nearest = u32::MAX;
            for (other_slot, lane) in self.player_slots.iter().enumerate() {
                if other_slot == slot {
                    continue;
                }
                let Some(other_id) = lane.object else {
                    continue;
                };
                if other_id.index == dead_index {
                    continue;
                }
                let Some(other) = self.objects.get(other_id) else {
                    continue;
                };
                let dx = pseudoabs32(position_delta32(other.x, point.x));
                let dz = pseudoabs32(position_delta32(other.z, point.z));
                let (major, minor) = (dx.max(dz), dx.min(dz));
                nearest = nearest.min(major.wrapping_add(minor >> 1));
            }
            // Oracle `uVar9 <= uVar10` replacement while scanning the
            // table downward is equivalent to a strict `>` scan upward:
            // the lowest-indexed maximum wins.
            if best.map_or(true, |(best_distance, _)| nearest > best_distance) {
                best = Some((nearest, point_index));
            }
        }
        best.map(|(_, point_index)| point_index)
    }

    /// Multiplayer respawn initializer - the `00437eac`/`00437d6a` pair.
    /// Selects the farthest STARTPOS candidate for `slot`, then re-seats
    /// that slot's player object on the point pose and restores the
    /// slot's clean lane (hull reload, loadout stores, targeting and rail
    /// defaults, zeroed dynamics). The oracle runs this inside the dead
    /// object's own turn whenever the active-player count reaches two;
    /// here it is an explicit host-driven primitive so every peer applies
    /// it at the same boundary and `digest()` stays
    /// identical. Returns `false` when the slot, its object, or any
    /// respawn candidate is unavailable.
    pub fn mp_respawn_player(&mut self, slot: usize) -> bool {
        if self.player_slots.is_empty() {
            return false;
        }
        let lane = match self.player_slots.get(slot) {
            Some(lane) => lane.clone(),
            None => return false,
        };
        let Some(object_id) = lane.object else {
            return false;
        };
        let Some(point_index) = self.mp_respawn_point_select(slot) else {
            return false;
        };
        let mut point = self.mp_respawn_points[point_index];
        if lane.platform.is_ground() {
            // STARTPOS entries keep the legacy helicopter deployed-gear
            // contact plane for aircraft respawns. Ground vehicles seat on
            // the terrain plane directly, so remove that aircraft-only
            // offset at the platform branch rather than changing the
            // helicopter table schema.
            point.alt -= 940_028;
        }
        let index = object_id.index;
        let key = object_key(index, object_id.generation);

        // Host-side spawn deconfliction: the oracle marker pose is kept
        // verbatim when clear; otherwise the deterministic ring search
        // finds the nearest offset that overlaps no collidable object,
        // so a respawning airframe never lands on a parked player, a
        // wreck, or mission hardware. The subject profile comes from the
        // live type registration - the wreck's retemplated collision
        // would understate the airframe about to be re-seated.
        let subject = self
            .destruction
            .get(&key)
            .map(|state| state.registration.collision)
            .unwrap_or_else(|| CollisionProfile::fallback(lane.platform.behavior()));
        let point = self.mp_spawn_pose(subject, index, point, slot);

        // Live-type facts the death transition masked away: the oracle
        // death body clears the scanner team/priority bits (`and byte
        // [flags],0x1f` analogue `&= !0xe0`) before the respawn branch
        // runs, so the restored low flags byte must come from the type
        // registration, not the wreck residue.
        let (live_flags, hit_points) = self
            .destruction
            .get(&key)
            .map(|state| (state.registration.flags, state.registration.hit_points))
            .unwrap_or((0, 0));
        let spawn_flags = self
            .player_slot_spawn_flags
            .get(slot)
            .copied()
            .unwrap_or(0);
        let move_facts = self.destruction.get(&key).map(|state| {
            (
                state.structure_verb,
                state.move_control,
                state.move_frames,
                state.move_rate,
            )
        });

        let Some(object) = self.objects.get_mut_index(index) else {
            return false;
        };
        object.alive = true;
        object.behavior = lane.platform.behavior();
        object.x = point.x;
        object.z = point.z;
        object.alt = point.alt;
        object.yaw = point.yaw;
        object.pitch = point.pitch;
        object.roll = point.roll;
        object.vx = 0;
        object.vz = 0;
        object.vy = 0;
        object.rotor = 0;
        object.damage = 0;
        object.age = 0;
        object.blast_radius = 0;
        object.hull = if hit_points > 0 { hit_points } else { object.hull.max(1) };
        object.dynamics = crate::helicopter_dynamics::HelicopterDynamics::default();
        // Restore the live type's low flags byte (active/collidable/air/
        // priority/team lanes) and clear the host dead marker; upper
        // host-metadata bits other than OBJECT_DEAD_FLAG are preserved.
        object.flags = (object.flags & !(object_flags::FLAGS_BYTE | OBJECT_DEAD_FLAG))
            | if live_flags != 0 {
                live_flags & object_flags::FLAGS_BYTE
            } else if spawn_flags != 0 {
                spawn_flags & object_flags::FLAGS_BYTE
            } else {
                object.flags & object_flags::TEMPLATE_BITS
            };
        let restored_flags = object.flags;

        // Fresh Live destruction state on the same generation key: the
        // wreck phase, death countdown, and kill bookkeeping are discarded
        // exactly as the oracle re-initializer overwrites the object's
        // parallel arrays. Type-configured move facts survive.
        if let Some(old) = self.destruction.get(&key).cloned() {
            let mut fresh = DestructionState::new(old.registration.clone(), restored_flags, index);
            if let Some((verb, control, frames, rate)) = move_facts {
                fresh.structure_verb = verb;
                fresh.move_control = control;
                fresh.move_frames = frames;
                fresh.move_rate = rate;
            }
            self.destruction.insert(key, fresh);
        }

        if let crate::vehicle::PlayerPlatform::Ground(ground) = lane.platform {
            // A dead vehicle's ground lanes may hold terminal speed, trim,
            // and fire state. Respawn reinitializes them to the same routed-
            // off manual baseline construction uses; route byte zero never
            // activates NPC route following.
            self.configure_ground_vehicle(object_id, ground.move_verb, 0, 0);
            self.player_ground.remove(&key);
        }

        // Lane restore: clean loadout/targeting/rail state with the same
        // object binding. When the respawned slot is the installed local
        // lane, refresh the workspace fields so HUD/camera reads agree.
        let mut restored = self
            .player_slot_spawn_lanes
            .get(slot)
            .cloned()
            .unwrap_or_else(|| lane.clone());
        restored.object = Some(object_id);
        // Oracle respawn initializer 00437d6a rewrites loadout, control,
        // attitude, altitude, and type state but has no write to the
        // object-indexed waypoint cursor DAT_004aa320. Route progress is
        // therefore part of the object lane that survives respawn, not part
        // of the clean spawn loadout snapshot.
        restored.active_waypoint = lane.active_waypoint;
        self.player_slots[slot] = restored;
        if self.local_player_slot as usize == slot {
            let lane = self.player_slots[slot].clone();
            self.install_player_lane(&lane);
        }
        true
    }
}
