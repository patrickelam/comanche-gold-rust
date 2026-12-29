//! Typed mission-view presentation boundary (modern-multiplayer spec §1).
//!
//! `MissionView` is an owned, read-only snapshot of every piece of
//! simulation state the mission presentation consumes: object transforms
//! and identities, visual AI articulation channels, player lane state,
//! weapons/targeting/HUD state, waypoints, mission/objective/wingman
//! state, kill statistics, paint bytes, missile links, ordnance owner
//! data, wind/tick/mission state, and one-shot presentation event queues.
//!
//! The boundary exists so that a local `cg_core::Sim` and a future network
//! replica can feed the same camera/world/HUD/MFD/effects/audio
//! presentation code. The view exposes no mutable `Sim` and no gameplay
//! write path; presentation-to-simulation input writes remain in the
//! session's input half and never pass through here.
//!
//! ## Snapshot cost
//!
//! `MissionView::from_sim` clones every occupied object-table slot
//! (including live residue, exactly the population `iter_indexed` yields)
//! plus the small per-object presentation channels. Object-table occupancy
//! in shipped missions is tens to low hundreds of slots, so the copy is
//! bounded and small next to the terrain march it feeds; the clone is
//! deterministic because iteration follows ascending slot order and every
//! keyed channel is copied per object in that same order. Waypoints,
//! player lanes, launcher missile links, and sound-loop bindings are
//! small fixed-or-mission-sized tables copied wholesale.
//!
//! ## Remaining sim-half couplings, deliberately outside the boundary
//!
//! - Camera snapshot production (`camera_object_snapshot`,
//!   `selected_teammate_snapshot`, teammate cycling in `mfd_tads.rs`)
//!   runs in the input/advance half, interleaved with MP authoritative
//!   smoothing, input application, and end-of-mission flow. Its output -
//!   `camera::ObjectSnapshot` values handed to the camera system - is
//!   already typed presentation data, so the replica seam is the snapshot
//!   production itself, not the camera math.
//! - The radar scope's terrain line-of-sight probe
//!   (`Sim::terrain_object_line_of_sight_clear`) stays sim-coupled in both
//!   the HUD scope and the moving-map page: the oracle probe has a paint
//!   -timer byte side effect on the scanned object, which is a simulation
//!   write the view must not perform. A replica would mirror the painted
//!   bytes instead.
//! - `handle_effects` owns the consume-once trigger effect queue because
//!   its trigger-voice busy/deadline writeback (`triggers.
//!   trigger_sound_started`) is a simulation input, not presentation.
//!   The positional/direct-voice one-shot queues, object sound loops, and
//!   the lock-warning channel are staged behind typed data: the host
//!   drains the two one-shot queues once per quantum at the advance
//!   boundary and every consumer reads slices or the view snapshot.
//! - `update_rotor_instrument`, the music/adaptive audio state machine,
//!   cheats, pause, and end-of-mission sequencing are input-half host
//!   glue that a network client replaces wholesale rather than mirrors.
//!
//! ## Generation-key rule
//!
//! The sim keys AI/owner/sound channels by `(index, generation)` and
//! retains residue entries for retired generations. `object_by_id` remains
//! available only as an oracle-semantics comparison helper because
//! `ObjectArena::get` is deliberately index-only. Presentation consumers use
//! strict `object_by_generation` resolution: a handle stale against the
//! occupying object yields `None`, so a recycled slot can never inherit the
//! prior entity's target, player, camera, audio, or render binding state.

use cg_core::object::ObjectId;
use cg_core::sim::{
    AircraftAiState, CollisionProfile, DirectVoiceEvent, GroundAiState, LandingCue, MissileState,
    ObjectSoundLoop, OwnerTargetTracking, PlayerKillStats, PlayerSlotState, PositionalSoundEvent,
    TargetMemory, WingmanTeamState,
};
use cg_core::{Object, WeaponSlot, WeaponStores};

/// One object-table entry in the presentation snapshot: the full object
/// clone plus every per-object channel presentation reads, resolved
/// against the occupying object's generation at snapshot time.
// Some channels are part of the boundary contract before their consumers
// finish migrating onto the view (see `MissionView`).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct ViewObject {
    /// Fixed oracle object-table slot.
    pub(crate) index: u32,
    /// Generation of the occupying object at snapshot time.
    pub(crate) generation: u32,
    /// Complete object state: transform, velocity, attitude, flags, hull,
    /// damage, age, rotor/effect lanes, blast radius, and helicopter
    /// dynamics.
    pub(crate) object: Object,
    /// Mission type-list index of the object's current type record, when
    /// the object carries a destruction/type registration.
    pub(crate) type_index: Option<u32>,
    /// Collision geometry of the object's *current* type pointer - the
    /// same retemplate-following profile `Sim::collision_profile_at`
    /// exports, including the behavior-shaped fallback for unregistered
    /// dynamic objects.
    pub(crate) collision: CollisionProfile,
    /// Visual ground-vehicle articulation channel (steering, turret
    /// servo lanes) for ground AI objects.
    pub(crate) ground_ai: Option<GroundAiState>,
    /// Visual aircraft articulation channel (wing stores rail, weapon
    /// class, target link) for NPC aircraft.
    pub(crate) aircraft_ai: Option<AircraftAiState>,
    /// Oracle per-object paint timer byte (`DAT_004aa7a8` analogue) read
    /// by the radar warnlock cue.
    pub(crate) paint: u8,
    /// Owner-link object slot for ordnance and damaging effect objects.
    pub(crate) ordnance_owner: Option<u32>,
    /// Persistent positional sound-loop binding, when nonzero-range.
    pub(crate) sound_loop: Option<ObjectSoundLoop>,
    /// Live guided-missile guidance state keyed by this slot.
    pub(crate) missile_state: Option<MissileState>,
    /// Parallel-array residue of a retired guided missile still visible
    /// in this slot (generation-guarded exactly like the sim export).
    pub(crate) retired_missile_state: Option<MissileState>,
    /// Effect-verb dispatch role resolved exactly as the simulation resolves
    /// it. Residue-honest constructors leave `object.rotor` to prior slot
    /// occupants, so effect rendering must not redispatch from that lane.
    pub(crate) effect_role: i64,
    /// Oracle `DAT_00492d80` flipbook frame side lane for effect playback.
    pub(crate) effect_frame: i32,
    /// Low byte of the animated-structure `DAT_00492d80` frame cell. This is
    /// the byte the oracle's object plot prologues copy into the template-
    /// selected face-animation register.
    pub(crate) structure_animation_frame: u8,
}

impl ViewObject {
    /// Object handle of this entry - index plus snapshot generation.
    pub(crate) fn id(&self) -> ObjectId {
        ObjectId {
            index: self.index,
            generation: self.generation,
        }
    }
}

/// One-shot presentation events drained from the simulation exactly once
/// by the host. The view carries them as typed data so audio/effects
/// consumers never need mutable sim access; drain timing remains a host
/// concern because the queues are consume-once simulation output.
#[derive(Debug, Clone, Default)]
pub(crate) struct PresentationEvents {
    /// Positional direct-fire/constructor one-shots.
    pub(crate) positional_sounds: Vec<PositionalSoundEvent>,
    /// Non-positional direct mixer-voice constructor reports.
    pub(crate) direct_voices: Vec<DirectVoiceEvent>,
    /// Trigger/ordnance presentation effects emitted by the runtime.
    pub(crate) effects: Vec<cg_mission::Effect>,
}

/// Owned read-only presentation snapshot of one simulation instant.
///
/// Object ordering is deterministic: entries ascend by fixed oracle
/// object-table slot, exactly matching `ObjectArena::iter_indexed`.
// The field set is the complete presentation-boundary contract of
// modern-multiplayer spec §1 up front; while consumer migration is in
// progress not every field has a reader yet.
#[allow(dead_code)]
#[derive(Clone)]
pub(crate) struct MissionView {
    pub(crate) tick: i64,
    /// Smoothly advancing state-sync presentation-clock server-tick estimate.
    /// Unlike `tick` (the newest coherent authoritative sample), this clock
    /// advances once per presented quantum and is suitable only for local
    /// presentation cadences. Single-player snapshots leave it absent because
    /// `tick` is already the exact simulation clock.
    pub(crate) presentation_clock_tick: Option<i64>,
    /// Mission end state: 0 running, 1 won, 2 ended, 3 lost.
    pub(crate) mission_state: i32,
    /// End-of-mission sequencing latch (`DAT_004b3ba0 == 2` analogue).
    pub(crate) mission_ended: bool,
    /// Byte-decoded wind gust state consumed by windsock articulation.
    pub(crate) wind: cg_mission::WindState,
    /// Occupied object-table entries in ascending slot order, including
    /// live residue exactly like the sim iteration presentation used.
    pub(crate) objects: Vec<ViewObject>,
    /// Local player object handle.
    pub(crate) player: Option<ObjectId>,
    /// Active lane weapon stores and mission loadout capacity caps.
    pub(crate) weapons: WeaponStores,
    pub(crate) weapon_capacity: WeaponStores,
    /// Current oracle-numbered weapon-class slot.
    pub(crate) selected_weapon: WeaponSlot,
    /// Player current/previous target handles.
    pub(crate) current_target: Option<ObjectId>,
    pub(crate) previous_target: Option<ObjectId>,
    /// Target-depth world cue for the enhanced rocket sight, `(x,z,alt)`.
    /// `None` means stock/no-lock presentation should use the legacy fixed
    /// direction projection.
    pub(crate) enhanced_rocket_solution_point: Option<(i64, i64, i64)>,
    /// TM-HOLD memory mode / TM priority mode control bits.
    pub(crate) tm_memory_mode: bool,
    pub(crate) tm_priority_mode: bool,
    /// Player six-slot target memory, including the HUD valid count and
    /// the presentation reveal countdown.
    pub(crate) target_memory: TargetMemory,
    /// Owner lane of the oracle target-tracking cache - the intentionally
    /// stale TD-box/steering position triple and its valid byte.
    pub(crate) owner_target_tracking: OwnerTargetTracking,
    /// Stores-rail position: 0 retracted, 0x40000000 fully presented.
    pub(crate) stores_rail: u32,
    /// Active player-lane EFAMS flag.
    pub(crate) efams: bool,
    /// Player landing-support cue state from the object scan.
    pub(crate) landing_cue: Option<LandingCue>,
    /// True only in the tick the FARP cascade serviced a weapon family.
    pub(crate) rearm_service_pulse: bool,
    /// Player route waypoints in object/world units.
    pub(crate) player_waypoints: Vec<(i64, i64)>,
    /// Highest latched A-route ordinal and the active route cursor.
    pub(crate) highest_waypoint: usize,
    pub(crate) active_waypoint: usize,
    pub(crate) waypoint_capture_radius: i64,
    /// Oracle KA team-mate state, the accepted wingman order, and the
    /// player-designated team-handoff target slot.
    pub(crate) wingman_team_state: WingmanTeamState,
    pub(crate) last_wingman_order: u32,
    pub(crate) wingman_handoff_target: i64,
    /// Mutable oracle objective lanes indexed by mission unit, plus the
    /// initial/remaining totals.
    pub(crate) objective_lanes: [i32; 64],
    pub(crate) objectives_remaining: i32,
    pub(crate) objectives_destroyed: i32,
    /// Per-player kill statistics for the ten oracle player slots.
    pub(crate) player_kill_stats: [PlayerKillStats; 10],
    /// Multiplayer lanes in server slot order; empty in single-player.
    /// Cloned so debrief/ranking rows and lane-aware HUD never need the sim.
    pub(crate) player_slots: Vec<PlayerSlotState>,
    pub(crate) local_player_slot: u32,
    /// Launcher-side guided-missile back-links (`DAT_0049ed80` analogue)
    /// keyed by launcher object slot: linked missile slot plus its
    /// guidance state, exactly what the Hellfire range-to-go bar reads.
    pub(crate) launcher_missiles: std::collections::HashMap<u32, (u32, MissileState)>,
    /// Persistent positional object-loop bindings keyed by
    /// `(index, generation)` - the complete scanner table the audio host
    /// iterates, including residue entries keyed by retired generations.
    pub(crate) object_sound_loops: std::collections::HashMap<u64, ObjectSoundLoop>,
    /// Hover-hold/Easy-flight-model assist fact the HUD pitch ladder
    /// reads. Derived from the host-installed flight services exactly as
    /// the direct consumer did; it is mission configuration, copied here
    /// so HUD production needs no sim access.
    pub(crate) hover_hold_assist: bool,
    /// One-shot presentation event queues. Empty in a plain `from_sim`
    /// snapshot; the host fills them through [`MissionView::drain_events_from`]
    /// at its consume-once boundary.
    pub(crate) events: PresentationEvents,
}

impl MissionView {
    /// Snapshot everything presentation reads from the simulation.
    ///
    /// Iteration is ascending slot order throughout, so the snapshot is
    /// deterministic. Object channels are resolved per object against
    /// that object's own current generation - see the module docs for the
    /// stale-generation residue caveat.
    pub(crate) fn from_sim(sim: &cg_core::Sim) -> Self {
        let mut objects = Vec::new();
        for (index, object) in sim.objects.iter_indexed() {
            let id = ObjectId {
                index,
                generation: object.generation,
            };
            objects.push(ViewObject {
                index,
                generation: object.generation,
                collision: sim.collision_profile_at(index, object),
                type_index: sim.object_type_index(id),
                ground_ai: sim.ground_ai_state(id),
                aircraft_ai: sim.aircraft_ai_state(id),
                paint: sim.paint_timer(index),
                ordnance_owner: sim.ordnance_owner_link(id),
                sound_loop: sim.object_sound_loop(id),
                missile_state: sim.missile_state(index),
                retired_missile_state: sim.retired_missile_state(index, object.generation),
                effect_role: sim.effect_visual_role(index, object.rotor),
                effect_frame: sim.effect_frame(index),
                structure_animation_frame: sim.structure_animation_frame(id),
                object: object.clone(),
            });
        }
        // The launcher-link table has no wholesale accessor; scan the
        // fixed oracle table domain. Empty slots miss the hash lookup
        // immediately, so the scan cost is negligible next to the frame.
        let mut launcher_missiles = std::collections::HashMap::new();
        for index in 0..cg_core::object::ORACLE_OBJECT_TABLE_SLOTS as u32 {
            if let Some(link) = sim.launcher_linked_missile(index) {
                launcher_missiles.insert(index, link);
            }
        }
        let mut objective_lanes = [0i32; 64];
        for (unit, lane) in objective_lanes.iter_mut().enumerate() {
            *lane = sim.objective_lane(cg_mission::UnitRef(unit as u32));
        }
        let mut player_kill_stats = [PlayerKillStats::default(); 10];
        for (slot, stats) in player_kill_stats.iter_mut().enumerate() {
            *stats = sim.player_kill_stats(slot as u32);
        }
        let hover_hold_assist = sim
            .flight
            .as_ref()
            .map(|services| {
                services.tuning.assists.hover_hold
                    || services.tuning.flight_model == cg_core::FlightModel::Easy
            })
            .unwrap_or(false);
        MissionView {
            tick: sim.tick,
            presentation_clock_tick: None,
            mission_state: sim.mission_state,
            mission_ended: sim.mission_ended(),
            wind: sim.wind,
            objects,
            player: sim.player,
            weapons: sim.weapons,
            weapon_capacity: sim.weapon_capacity,
            selected_weapon: sim.selected_weapon,
            current_target: sim.current_target,
            previous_target: sim.previous_target,
            enhanced_rocket_solution_point: sim.enhanced_rocket_solution_point(),
            tm_memory_mode: sim.tm_memory_mode,
            tm_priority_mode: sim.tm_priority_mode,
            target_memory: sim.target_memory.clone(),
            owner_target_tracking: sim.owner_target_tracking,
            stores_rail: sim.stores_rail,
            efams: sim.efams,
            landing_cue: sim.landing_cue,
            rearm_service_pulse: sim.rearm_service_pulse,
            player_waypoints: sim.player_waypoints.clone(),
            highest_waypoint: sim.highest_waypoint,
            active_waypoint: sim.active_waypoint,
            waypoint_capture_radius: sim.waypoint_capture_radius,
            wingman_team_state: sim.wingman_team_state(),
            last_wingman_order: sim.last_wingman_order(),
            wingman_handoff_target: sim.wingman_handoff_target_slot(),
            objective_lanes,
            objectives_remaining: sim.mission_objectives_remaining(),
            objectives_destroyed: sim.mission_objectives_destroyed(),
            player_kill_stats,
            player_slots: sim.player_slots.clone(),
            local_player_slot: sim.local_player_slot,
            launcher_missiles,
            object_sound_loops: sim.object_sound_loops().clone(),
            hover_hold_assist,
            events: PresentationEvents::default(),
        }
    }

    /// Drain the consume-once presentation event queues out of the sim
    /// into this snapshot. This is the only view constructor touching
    /// mutable simulation state, and it exists because the oracle queues
    /// are drain-once channels: the host chooses the drain boundary (once
    /// per input quantum, exactly as the direct audio handlers did) and
    /// presentation consumers then read typed event data only.
    pub(crate) fn drain_events_from(&mut self, sim: &mut cg_core::Sim) {
        self.events.positional_sounds = sim.drain_positional_sound_events();
        self.events.direct_voices = sim.drain_direct_voice_events();
        self.events.effects = sim.drain_effects();
    }

    /// Occupying object-table entry at one fixed slot, or None when the
    /// slot is vacant.
    pub(crate) fn object(&self, index: u32) -> Option<&ViewObject> {
        self.objects
            .binary_search_by_key(&index, |entry| entry.index)
            .ok()
            .map(|position| &self.objects[position])
    }

    /// Oracle object-handle resolution. Deliberately index-only, matching
    /// `ObjectArena::get`: ordinary oracle-facing access does not
    /// invalidate the handle on slot reuse.
    pub(crate) fn object_by_id(&self, id: ObjectId) -> Option<&ViewObject> {
        self.object(id.index)
    }

    /// Strict `(index, generation)` entity resolution - the network
    /// replica identity rule of the modern-multiplayer spec. A recycled
    /// slot with a new generation is a new entity and does not resolve
    /// through a stale handle here.
    pub(crate) fn object_by_generation(&self, id: ObjectId) -> Option<&ViewObject> {
        self.object(id.index)
            .filter(|entry| entry.generation == id.generation)
    }

    /// Local player object entry, resolved with full wire identity. A stale
    /// lane handle must never resolve to a new-generation occupant of the same
    /// oracle slot after reordered death/respawn or retirement updates.
    pub(crate) fn player_object(&self) -> Option<&ViewObject> {
        self.player.and_then(|id| self.object_by_generation(id))
    }

    /// Multiplayer lane owning this object, resolved with full generation
    /// identity. Remote-player HUD presentation uses the lane's replicated
    /// weapon/targeting state rather than the local player's workspace.
    pub(crate) fn player_slot_for_object(&self, id: ObjectId) -> Option<&PlayerSlotState> {
        self.player_slots
            .iter()
            .find(|lane| lane.object == Some(id))
    }

    /// Whether a current player lane owns this object and selected the EFAMS
    /// external-stores loadout. Lane object references carry full generation
    /// identity, so a recycled slot cannot inherit the prior occupant's wings.
    pub(crate) fn player_lane_efams(&self, id: ObjectId) -> bool {
        self.player_slot_for_object(id)
            .is_some_and(|lane| lane.efams)
    }

    /// Visual ground-articulation channel resolved exactly like
    /// `Sim::ground_ai_state`: the handle's generation must match the
    /// occupying object (see the module generation-key caveat).
    pub(crate) fn ground_ai(&self, id: ObjectId) -> Option<GroundAiState> {
        self.object_by_generation(id).and_then(|entry| entry.ground_ai)
    }

    /// Visual aircraft-articulation channel resolved exactly like
    /// `Sim::aircraft_ai_state`.
    pub(crate) fn aircraft_ai(&self, id: ObjectId) -> Option<AircraftAiState> {
        self.object_by_generation(id)
            .and_then(|entry| entry.aircraft_ai)
    }

    /// Ordnance owner-link resolution matching `Sim::ordnance_owner_link`.
    pub(crate) fn ordnance_owner(&self, id: ObjectId) -> Option<u32> {
        self.object_by_generation(id)
            .and_then(|entry| entry.ordnance_owner)
    }

    /// Render-binding type validity check, the view form of
    /// `object_binding_matches_current_type`: the slot's current type
    /// index must equal the binding's live type or its baked-in adjacent
    /// dead type.
    pub(crate) fn binding_matches_type(
        &self,
        index: u32,
        type_index: u32,
        dead_type_index: Option<u32>,
    ) -> bool {
        let Some(entry) = self.object(index) else {
            return false;
        };
        if type_index == u32::MAX {
            // Multiplayer player airframes are registered with the sentinel
            // type index. The network view normalizes that sentinel to
            // `None`, while a local multiplayer setup view retains the
            // explicit registration value; both denote the same player
            // airframe binding.
            return entry.type_index.is_none() || entry.type_index == Some(u32::MAX);
        }
        entry
            .type_index
            .is_some_and(|current| current == type_index || dead_type_index == Some(current))
    }

    /// Launcher-side guided-missile back-link, exactly the data
    /// `Sim::launcher_linked_missile` returns for the launcher slot.
    pub(crate) fn launcher_linked_missile(
        &self,
        launcher_index: u32,
    ) -> Option<(u32, MissileState)> {
        self.launcher_missiles.get(&launcher_index).copied()
    }

    /// Position the HUD/steering tracks for the current target: the owner
    /// cache triple, gated on the current-target link exactly like
    /// `Sim::target_tracking_position`. Tuple order is `(x, alt/y, z)`.
    pub(crate) fn target_tracking_position(&self) -> Option<(i64, i64, i64)> {
        self.current_target?;
        Some((
            self.owner_target_tracking.x,
            self.owner_target_tracking.y,
            self.owner_target_tracking.z,
        ))
    }

    /// Current mutable objective lane for one mission unit.
    pub(crate) fn objective_lane(&self, unit: cg_mission::UnitRef) -> i32 {
        if unit.0 < 64 {
            self.objective_lanes[unit.0 as usize]
        } else {
            0
        }
    }

    /// Remaining objective count in one unit's lane, the view form of the
    /// `radar_objective_count` host helper's sim input.
    pub(crate) fn unit_remaining_objectives(&self, unit: cg_mission::UnitRef) -> i32 {
        self.objective_lane(unit).max(0)
    }

    /// Player object handle bound to one multiplayer lane, the view form
    /// of `Sim::player_slot_object`.
    pub(crate) fn player_slot_object(&self, slot: usize) -> Option<ObjectId> {
        self.player_slots.get(slot).and_then(|lane| lane.object)
    }

    /// Kill statistics for one oracle player slot, the view form of
    /// `Sim::player_kill_stats`. Out-of-range slots read zero exactly like
    /// a never-initialized oracle lane.
    pub(crate) fn kill_stats(&self, slot: u32) -> PlayerKillStats {
        self.player_kill_stats
            .get(slot as usize)
            .copied()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_object(behavior: cg_core::object::Behavior) -> Object {
        Object {
            generation: 0,
            alive: true,
            behavior,
            unit: None,
            x: 0,
            z: 0,
            alt: 0,
            flags: cg_core::object::object_flags::VALID,
            damage: 0,
            hull: 1,
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default(),
        }
    }

    #[test]
    fn view_objects_follow_ascending_slot_order() {
        let mut sim = cg_core::Sim::new();
        let first = sim.objects.spawn(test_object(cg_core::object::Behavior::Vehicle));
        let second = sim.objects.spawn(test_object(cg_core::object::Behavior::Structure));
        let third = sim.objects.spawn(test_object(cg_core::object::Behavior::Helicopter));

        let view = MissionView::from_sim(&sim);
        let indices: Vec<u32> = view.objects.iter().map(|entry| entry.index).collect();
        assert_eq!(indices, vec![first.index, second.index, third.index]);
        assert!(indices.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn view_object_lookup_matches_sim_resolution() {
        let mut sim = cg_core::Sim::new();
        let id = sim.objects.spawn(test_object(cg_core::object::Behavior::Vehicle));
        sim.objects.get_mut(id).unwrap().x = 0x1234;

        let view = MissionView::from_sim(&sim);
        let entry = view.object_by_id(id).expect("bound object resolves");
        assert_eq!(entry.object.x, 0x1234);
        assert_eq!(entry.generation, id.generation);
        assert!(view.object(id.index + 1).is_none());
    }

    #[test]
    fn generation_identity_distinguishes_recycled_slots() {
        let mut sim = cg_core::Sim::new();
        let original = sim.objects.spawn(test_object(cg_core::object::Behavior::Vehicle));
        sim.objects.despawn(original);
        let recycled = sim.objects.spawn(test_object(cg_core::object::Behavior::Vehicle));
        assert_eq!(original.index, recycled.index);
        assert_ne!(original.generation, recycled.generation);

        let view = MissionView::from_sim(&sim);
        // Oracle index-only resolution still resolves through the stale
        // handle, exactly like `ObjectArena::get`.
        assert!(view.object_by_id(original).is_some());
        assert_eq!(
            view.object_by_id(original).unwrap().generation,
            recycled.generation
        );
        // Strict generation resolution rejects the recycled entity.
        assert!(view.object_by_generation(original).is_none());
        assert!(view.object_by_generation(recycled).is_some());
    }

    #[test]
    fn player_object_rejects_stale_generation_after_slot_reuse() {
        let mut sim = cg_core::Sim::new();
        let original = sim
            .objects
            .spawn_player(test_object(cg_core::object::Behavior::Helicopter));
        sim.player = Some(original);
        sim.objects.despawn(original);
        let recycled = sim
            .objects
            .spawn_player(test_object(cg_core::object::Behavior::Helicopter));
        assert_eq!(original.index, recycled.index);
        assert_ne!(original.generation, recycled.generation);

        let mut view = MissionView::from_sim(&sim);
        assert!(view.player_object().is_none());
        view.player = Some(recycled);
        assert!(view.player_object().is_some());
    }

    #[test]
    fn player_lane_state_copies_into_the_view() {
        let mut sim = cg_core::Sim::new();
        let player = sim
            .objects
            .spawn_player(test_object(cg_core::object::Behavior::Helicopter));
        sim.player = Some(player);
        *sim.weapons.ammunition_mut(WeaponSlot::Cannon) = 500;
        *sim.weapons.ammunition_mut(WeaponSlot::Rockets) = 38;
        sim.stores_rail = 0x4000_0000;
        sim.efams = true;
        sim.tm_memory_mode = true;
        sim.tm_priority_mode = true;
        sim.active_waypoint = 2;
        sim.highest_waypoint = 3;
        sim.player_waypoints = vec![(1, 2), (3, 4), (5, 6)];

        let view = MissionView::from_sim(&sim);
        assert_eq!(view.player, Some(player));
        assert!(view.player_object().is_some());
        assert_eq!(view.weapons.ammunition(WeaponSlot::Cannon), 500);
        assert_eq!(view.weapons.ammunition(WeaponSlot::Rockets), 38);
        assert_eq!(view.stores_rail, 0x4000_0000);
        assert!(view.efams);
        assert!(view.tm_memory_mode);
        assert!(view.tm_priority_mode);
        assert_eq!(view.active_waypoint, 2);
        assert_eq!(view.highest_waypoint, 3);
        assert_eq!(view.player_waypoints, vec![(1, 2), (3, 4), (5, 6)]);
    }

    #[test]
    fn hud_lane_state_is_copied_not_borrowed() {
        let mut sim = cg_core::Sim::new();
        sim.target_memory.valid_count = 4;
        sim.target_memory.presentation_countdown = 3;
        sim.target_memory.slots[0].position = (10, 20, 30);
        sim.target_memory.slots[0].id = Some(ObjectId {
            index: 42,
            generation: 7,
        });
        sim.owner_target_tracking.valid = 1;
        sim.owner_target_tracking.x = 100;
        sim.owner_target_tracking.y = 200;
        sim.owner_target_tracking.z = 300;

        let mut view = MissionView::from_sim(&sim);
        assert_eq!(view.target_memory.valid_count, 4);
        assert_eq!(view.target_memory.presentation_countdown, 3);
        assert_eq!(view.target_memory.slots[0].position, (10, 20, 30));
        // Mutating the sim afterwards must not touch the snapshot.
        sim.target_memory.valid_count = 0;
        assert_eq!(view.target_memory.valid_count, 4);
        // Target-tracking exposure gates on the current-target link
        // exactly like the sim query.
        assert!(view.target_tracking_position().is_none());
        view.current_target = Some(ObjectId {
            index: 42,
            generation: 7,
        });
        assert_eq!(
            view.target_tracking_position(),
            Some((100, 200, 300))
        );
    }

    #[test]
    fn objective_and_kill_stat_lanes_copy() {
        let mut sim = cg_core::Sim::new();
        let mut lanes = [0i32; 64];
        lanes[5] = 7;
        lanes[9] = -2;
        sim.install_objective_lanes(lanes);

        let view = MissionView::from_sim(&sim);
        assert_eq!(view.objective_lane(cg_mission::UnitRef(5)), 7);
        assert_eq!(view.objective_lane(cg_mission::UnitRef(9)), -2);
        assert_eq!(view.objective_lane(cg_mission::UnitRef(64)), 0);
        assert_eq!(view.unit_remaining_objectives(cg_mission::UnitRef(5)), 7);
        assert_eq!(view.unit_remaining_objectives(cg_mission::UnitRef(9)), 0);
        assert_eq!(view.objectives_remaining, 7);
        assert_eq!(view.player_kill_stats.len(), 10);
    }

    #[test]
    fn binding_type_match_follows_live_and_dead_type_indexes() {
        let view = MissionView::from_sim(&cg_core::Sim::new());
        assert!(!view.binding_matches_type(10, 3, None));
    }
}
