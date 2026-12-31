//! Authoritative world projection.
//!
//! The projector reads `cg_core::Sim` state into transport-independent
//! `cg-netproto` wire values. It never mutates gameplay state; the only sim
//! mutations are the documented consume-once presentation drains (effects,
//! sound constructors, and object lifecycle edges), which every host is
//! required to consume and which do not feed back into gameplay.

use cg_core::sim::Sim;
use cg_core::ObjectId;
use cg_netproto::*;
use std::collections::{HashMap, HashSet};

fn i32_lane(value: i64) -> i32 {
    value as i32
}

fn u32_count(value: i64) -> u32 {
    value.clamp(0, u32::MAX as i64) as u32
}

fn object_ref(id: Option<ObjectId>) -> ObjectRef {
    ObjectRef::from_object_id(id)
}

fn pack_i32_bytes(bytes: &[u8]) -> i32 {
    let mut padded = [0u8; 4];
    let count = bytes.len().min(4);
    padded[..count].copy_from_slice(&bytes[..count]);
    i32::from_le_bytes(padded)
}

fn stores_wire(stores: cg_core::WeaponStores) -> [u32; 8] {
    [
        u32_count(stores.cannon),
        u32_count(stores.rockets),
        u32_count(stores.stingers),
        u32_count(stores.hellfires),
        u32_count(stores.artillery),
        u32_count(stores.wingmen),
        u32_count(stores.sidewinders),
        u32_count(stores.coax),
    ]
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Coarse object-change detector. It compares the complete quantized wire
/// entry apart from its server tick, so unchanged static objects are
/// suppressed but any transform, lifecycle, type, visual-AI, damage, or
/// presentation channel change re-emits a complete object state.
#[derive(Debug, Default)]
pub struct ObjectChangeDetector {
    signatures: HashMap<(u16, u32), u64>,
}

impl ObjectChangeDetector {
    pub fn clear(&mut self) {
        self.signatures.clear();
    }

    pub fn signature(object: &ObjectState) -> u64 {
        let mut canonical = object.clone();
        canonical.server_tick = 0;
        let mut bytes = Vec::with_capacity(OBJECT_ENTRY_LEN);
        encode_object_entry(&canonical, &mut bytes);
        fnv1a(&bytes)
    }

    /// Observe one object and return whether it changed since the previous
    /// accepted projection for the same `(index, generation)` identity.
    pub fn observe(&mut self, object: &ObjectState) -> bool {
        let key = (object.index, object.generation);
        let signature = Self::signature(object);
        let changed = self.signatures.get(&key) != Some(&signature);
        self.signatures.insert(key, signature);
        changed
    }

    /// Seed every entry as already transmitted without emitting a delta.
    pub fn seed<'a>(&mut self, objects: impl IntoIterator<Item = &'a ObjectState>) {
        self.signatures.clear();
        for object in objects {
            self.signatures
                .insert((object.index, object.generation), Self::signature(object));
        }
    }

    /// Forget identities whose just-projected entries were dropped by output
    /// backpressure before reaching the lobby bridge. Forgetting rather than
    /// restoring the prior hash is deliberate: the next projection re-emits a
    /// complete state, which is always idempotent for the replica.
    pub fn forget_entries<'a>(&mut self, objects: impl IntoIterator<Item = &'a ObjectState>) {
        for object in objects {
            self.signatures.remove(&(object.index, object.generation));
        }
    }

    /// Drop signatures for generations no longer represented in the object
    /// arena. Generations are monotonic per slot, so without this bound a
    /// long mission would accumulate one dead map entry for every reuse.
    pub fn retain_current<'a>(&mut self, objects: impl IntoIterator<Item = &'a ObjectState>) {
        let current: HashSet<(u16, u32)> = objects
            .into_iter()
            .map(|object| (object.index, object.generation))
            .collect();
        self.signatures.retain(|key, _| current.contains(key));
    }

    pub fn len(&self) -> usize {
        self.signatures.len()
    }
}

/// World projector: stable baseline/update/event sequence allocation
/// plus coarse object suppression state.
pub struct WorldProjection {
    pub baseline_id: u32,
    pub update_seq: u64,
    pub next_event_id: u64,
    objects: ObjectChangeDetector,
}

impl Default for WorldProjection {
    fn default() -> Self {
        Self::new()
    }
}

impl WorldProjection {
    pub fn new() -> Self {
        Self {
            baseline_id: 0,
            update_seq: 0,
            next_event_id: 1,
            objects: ObjectChangeDetector::default(),
        }
    }

    fn alloc_event_id(&mut self) -> u64 {
        let id = self.next_event_id;
        self.next_event_id = self.next_event_id.wrapping_add(1).max(1);
        id
    }

    /// Project one object-table row. Residue rows are retained deliberately:
    /// oracle kill-self leaves presentation-visible residue in the slot, and
    /// the generation is part of identity for replica invalidation.
    pub fn project_object(sim: &Sim, index: u32, object: &cg_core::Object, server_tick: u64) -> ObjectState {
        let id = ObjectId { index, generation: object.generation };
        let collision = sim.collision_profile_at(index, object);
        let mut visual_ai = [0i32; 8];
        let mut visual_target = ObjectRef::invalid();
        if let Some(ai) = sim.aircraft_ai_state(id) {
            visual_target = object_ref(ai.target);
            visual_ai = [
                i32::from(ai.route),
                i32::from(ai.control),
                pack_i32_bytes(&ai.controls.bytes[..4]),
                pack_i32_bytes(&ai.controls.bytes[4..]),
                i32::from(ai.ammo[0]) | i32::from(ai.ammo[1]) << 8 | i32::from(ai.ammo[2]) << 16,
                ai.target_range as i32,
                ai.wing_aux_rail,
                i32::from(ai.cannon_noise) | i32::from(ai.airp_fire_timer) << 8,
            ];
        } else if let Some(ai) = sim.ground_ai_state(id) {
            visual_target = object_ref(ai.target);
            visual_ai = [
                i32::from(ai.route),
                i32::from(ai.control),
                ai.steering_angle() as i32,
                ai.desired_turret_yaw as i32,
                ai.actual_turret_yaw as i32,
                ai.desired_turret_pitch,
                ai.actual_turret_pitch,
                // Lane 7 carries the signed speed lane: client-side ground
                // prediction rebases its drivetrain from it. Speeds are small
                // multiple-of-mph values far inside the i32 range.
                ai.actual_speed().clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            ];
        } else if let Some(missile) = sim.missile_state(index) {
            visual_ai = [
                missile.own_target as i32,
                missile.owner as i32,
                missile.guidance_range as i32,
                missile.half_range as i32,
                missile.loft_bias as i32,
                missile.desired_pitch,
                missile.desired_yaw as i32,
                i32::from(missile.sidewinder) | i32::from(missile.beam_rider) << 1,
            ];
        } else if matches!(
            object.behavior,
            cg_core::object::Behavior::Structure | cg_core::object::Behavior::Windsock
        ) {
            visual_ai[VISUAL_AI_STRUCTURE_ANIMATION_FRAME] =
                i32::from(sim.structure_animation_frame(id));
        }
        let sound = sim.object_sound_loop(id);
        let owner_index = sim.ordnance_owner_link(id);
        let live = object.has_live_flags_byte();
        ObjectState {
            server_tick,
            index: index.min(u16::MAX as u32) as u16,
            generation: object.generation,
            behavior: behavior_to_wire(object.behavior),
            alive: u8::from(object.alive),
            lifecycle: if live { 1 } else { 2 },
            unit: object.unit.map(|unit| unit.0.min(u16::MAX as u32) as u16).unwrap_or(0),
            type_index: sim.object_type_index(id).unwrap_or(u32::MAX),
            flags: object.flags,
            hull: object.hull,
            damage: object.damage,
            age: object.age,
            x: i32_lane(object.x),
            z: i32_lane(object.z),
            alt: i32_lane(object.alt),
            vx: i32_lane(object.vx),
            vz: i32_lane(object.vz),
            vy: i32_lane(object.vy),
            pitch: object.pitch,
            yaw: object.yaw,
            roll: object.roll,
            rotor: i32_lane(object.rotor),
            blast_radius: i32_lane(object.blast_radius),
            collision_extents: [
                i32_lane(collision.coarse_radius),
                i32_lane(collision.horizontal_radius),
                i32_lane(collision.lower_extent),
                i32_lane(collision.upper_extent),
            ],
            visual_ai,
            visual_target,
            effect_ordnance: pack_effect_ordnance(
                sim.missile_state(index)
                    .map(|state| state.own_target as u32)
                    .unwrap_or(0),
                if object.behavior == cg_core::object::Behavior::Effect {
                    sim.effect_visual_role(index, object.rotor)
                } else {
                    0
                },
                if object.behavior == cg_core::object::Behavior::Effect {
                    sim.effect_frame(index)
                } else {
                    0
                },
            ),
            paint: sim.paint_timer(index),
            ordnance_owner_slot: owner_index.map(|index| index as i32).unwrap_or(-1),
            route: sim.objects.route_control(id).map(|(route, _)| route).unwrap_or(0),
            control_state: sim.objects.route_control(id).map(|(_, control)| control).unwrap_or(0),
            sound_number: sound.map(|sound| sound.sound_number).unwrap_or(0),
            sound_range_class: sound.map(|sound| sound.range_class).unwrap_or(0),
            sound_base_pitch: sound.map(|sound| sound.base_pitch).unwrap_or(0),
        }
    }

    /// Project every represented object row in fixed object-table order.
    pub fn project_objects(sim: &Sim, server_tick: u64) -> Vec<ObjectState> {
        sim.objects
            .iter_indexed()
            .map(|(index, object)| Self::project_object(sim, index, object, server_tick))
            .collect()
    }

    /// Project one player lane, including the complete helicopter dynamics
    /// state required for client-side ownship prediction rebasing.
    /// `input_frontier` is the `(continuous, edge)` applied-input frontier
    /// for this lane at exactly `server_tick`; carrying it inside the lane
    /// keeps every rebase ingredient coherent with one authoritative tick.
    pub fn project_lane(
        sim: &Sim,
        lane_index: usize,
        server_tick: u64,
        input_frontier: (u32, u32),
    ) -> Option<LaneState> {
        let lane = sim.player_slots.get(lane_index)?;
        let object_id = lane.object;
        let object = object_id.and_then(|id| sim.objects.get(id));
        let dynamics = object
            .map(|object| HelicopterDynamics::from(object.dynamics))
            .unwrap_or_default();
        let mut target_memory = [TargetMemorySlot::default(); 6];
        for (wire, memory) in target_memory.iter_mut().zip(lane.target_memory.slots.iter()) {
            *wire = TargetMemorySlot {
                target: object_ref(memory.id),
                weight: memory.weight,
                // cg-core stores target-memory triples in acquisition order
                // `(x, alt, z)`; the wire lanes are canonical x/z/alt.
                x: i32_lane(memory.position.0),
                z: i32_lane(memory.position.2),
                alt: i32_lane(memory.position.1),
                valid: u8::from(memory.valid),
            };
        }
        let stats = sim.player_kill_stats(lane_index as u32);
        let landing_cue = sim.player_slot_landing_cue(lane_index);
        Some(LaneState {
            server_tick,
            lane: lane_index as u8,
            object: object_ref(object_id),
            weapons: stores_wire(lane.weapons),
            weapon_capacity: stores_wire(lane.weapon_capacity),
            selected_weapon: lane.selected_weapon.index() as u8,
            current_target: object_ref(lane.current_target),
            previous_target: object_ref(lane.previous_target),
            target_memory,
            target_memory_valid_count: lane.target_memory.valid_count,
            target_memory_active: lane.target_memory.active as u8,
            target_memory_countdown: lane.target_memory.presentation_countdown,
            tracking_x: i32_lane(lane.owner_target_tracking.x),
            tracking_z: i32_lane(lane.owner_target_tracking.z),
            tracking_alt: i32_lane(lane.owner_target_tracking.y),
            tracking_valid: lane.owner_target_tracking.valid,
            targeting_mode_bits: u8::from(lane.tm_memory_mode)
                | u8::from(lane.tm_priority_mode) << 1
                | u8::from(lane.tm_memory_scan_pending) << 2,
            queued_target_scans: lane.queued_target_scans,
            queued_waypoint_cycles: lane.queued_waypoint_cycles,
            active_waypoint: lane.active_waypoint.min(u8::MAX as usize) as u8,
            fire_quanta: lane.fire_quanta,
            cannon_signature_timer: lane.cannon_signature_timer,
            signature_suppression_countdown: lane.signature_suppression_countdown,
            signature_suppression_pending: u8::from(lane.signature_suppression_pending),
            efams: u8::from(lane.efams),
            stores_rail: lane.stores_rail,
            rail_animating: u8::from(lane.rail_animating),
            rail_reversing: u8::from(lane.rail_reversing),
            pending_hardpoint: lane
                .pending_hardpoint
                .map(|slot| slot.index() as u8)
                .unwrap_or(255),
            hardpoint_counter: lane.hardpoint_counter as u8,
            landing_cue_valid: u8::from(landing_cue.is_some()),
            landing_cue_horizontal_distance: landing_cue.map(|cue| cue.horizontal_distance).unwrap_or(0),
            landing_cue_effective_radius: landing_cue.map(|cue| cue.effective_radius).unwrap_or(0),
            dynamics,
            continuous_input_seq_applied: input_frontier.0,
            edge_input_seq_applied: input_frontier.1,
            kill_stats: [
                stats.mission_objectives,
                stats.targets,
                stats.others,
                stats.neutral,
                stats.fratricide,
                stats.player_kills,
                stats.deaths,
            ],
        })
    }

    /// Project all player lanes. `input_frontiers` is indexed by lane and
    /// carries each lane's `(continuous, edge)` applied-input frontier at
    /// exactly `server_tick`; lanes beyond the slice length project a zero
    /// frontier, which is correct before that lane's first input.
    pub fn project_lanes(sim: &Sim, server_tick: u64, input_frontiers: &[(u32, u32)]) -> Vec<LaneState> {
        (0..sim.player_slots.len())
            .map(|lane| (lane, input_frontiers.get(lane).copied().unwrap_or((0, 0))))
            .filter_map(|(lane, frontier)| Self::project_lane(sim, lane, server_tick, frontier))
            .collect()
    }

    /// Fixed mission/objective/wingman trailer. The wingman order is the
    /// oracle persistent order dword exposed by cg-core; presentation must not
    /// reconstruct or infer it from individual command edges.
    pub fn project_mission(sim: &Sim) -> MissionTrailer {
        let wingman_state = match sim.wingman_team_state() {
            cg_core::sim::WingmanTeamState::Unavailable => 0,
            cg_core::sim::WingmanTeamState::Down => 1,
            cg_core::sim::WingmanTeamState::Active => 2,
        };
        MissionTrailer {
            mission_state: sim.mission_state,
            mission_ended: u8::from(sim.mission_ended()),
            objectives_remaining: sim.mission_objectives_remaining(),
            objectives_destroyed: sim.mission_objectives_destroyed(),
            active_waypoint: sim
                .player_slots
                .first()
                .map(|lane| lane.active_waypoint)
                .unwrap_or(sim.active_waypoint)
                .min(u16::MAX as usize) as u16,
            highest_waypoint: sim.highest_waypoint.min(u16::MAX as usize) as u16,
            wingman_state,
            wingman_order: sim.last_wingman_order(),
            wingman_handoff_target: sim.wingman_handoff_target_slot() as i32,
        }
    }

    /// Drain consume-once presentation queues and assign stable monotonic
    /// event ids. The ordering across independent sim queues is canonicalized
    /// as lifecycle, positional sound, lane-derived FARP service reports,
    /// direct voice, then trigger/effect records; each individual queue
    /// preserves its own occurrence order.
    pub fn drain_events(&mut self, sim: &mut Sim, server_tick: u64) -> Vec<WorldEvent> {
        let mut events = Vec::new();
        for lifecycle in sim.objects.take_lifecycle_events() {
            let id = self.alloc_event_id();
            events.push(WorldEvent {
                event_id: id,
                server_tick,
                kind: if lifecycle.allocated {
                    event_kind::LIFECYCLE_ALLOCATED
                } else {
                    event_kind::LIFECYCLE_RETIRED
                },
                object: ObjectRef::new(lifecycle.index, lifecycle.generation),
                x: i32_lane(lifecycle.x),
                z: i32_lane(lifecycle.z),
                alt: i32_lane(lifecycle.alt),
                a: behavior_to_wire(lifecycle.behavior) as i32,
                b: lifecycle.flags as i32,
                payload: Vec::new(),
            });
        }
        for sound in sim.drain_positional_sound_events() {
            let id = self.alloc_event_id();
            events.push(WorldEvent {
                event_id: id,
                server_tick,
                kind: event_kind::POSITIONAL_SOUND,
                object: object_ref(sound.source),
                x: i32_lane(sound.x),
                z: i32_lane(sound.z),
                alt: i32_lane(sound.alt),
                a: i32::from(sound.spec.sound_number),
                b: i32::from(sound.spec.range_class),
                payload: Vec::new(),
            });
        }
        // FARP resupply is authoritative lane gameplay, but its WARNLOCK
        // report is a one-shot positional presentation event. It cannot be
        // carried as a sampled lane boolean because world deltas run at 10 Hz
        // while the authoritative pulse exists for one 60 Hz tick. The stable
        // event id and repetition window preserve exactly-once client audio
        // under loss and retransmission.
        for lane_index in 0..sim.player_slots.len() {
            if !sim.player_slot_rearm_service_pulse(lane_index) {
                continue;
            }
            let Some(object_id) = sim.player_slot_object(lane_index) else {
                continue;
            };
            let Some(object) = sim.objects.get(object_id) else {
                continue;
            };
            let id = self.alloc_event_id();
            events.push(WorldEvent {
                event_id: id,
                server_tick,
                kind: event_kind::POSITIONAL_SOUND,
                object: object_ref(Some(object_id)),
                x: i32_lane(object.x),
                z: i32_lane(object.z),
                alt: i32_lane(object.alt),
                a: 14,
                b: 5,
                payload: Vec::new(),
            });
        }
        for voice in sim.drain_direct_voice_events() {
            let code = match voice {
                cg_core::sim::DirectVoiceEvent::ArtilleryLaunchReport => 1,
                cg_core::sim::DirectVoiceEvent::WingmanHandoffAcknowledge => 2,
            };
            let id = self.alloc_event_id();
            events.push(WorldEvent {
                event_id: id,
                server_tick,
                kind: event_kind::DIRECT_VOICE,
                object: ObjectRef::invalid(),
                x: 0,
                z: 0,
                alt: 0,
                a: code,
                b: 0,
                payload: Vec::new(),
            });
        }
        for effect in sim.drain_effects() {
            use cg_mission::Effect;
            let (kind, a, b, payload) = match effect {
                Effect::Win => (event_kind::TRIGGER_WIN, 0, 0, Vec::new()),
                Effect::Lose => (event_kind::TRIGGER_LOSE, 0, 0, Vec::new()),
                Effect::End => (event_kind::TRIGGER_END, 0, 0, Vec::new()),
                Effect::Text { id } => (event_kind::TRIGGER_TEXT, id as i32, 0, Vec::new()),
                Effect::PlaySound { asset, trigger } => (
                    event_kind::TRIGGER_SOUND,
                    0,
                    if trigger { 1 } else { 0 },
                    asset.0.to_vec(),
                ),
                Effect::Kill { unit } => (event_kind::GROUP_KILL, unit.0 as i32, 0, Vec::new()),
                Effect::Vaporize { unit } => (event_kind::GROUP_VAPORIZE, unit.0 as i32, 0, Vec::new()),
                Effect::Route { unit, route } => (event_kind::GROUP_ROUTE, unit.0 as i32, route as i32, Vec::new()),
                Effect::SetAi { unit, ai } => (event_kind::GROUP_SET_AI, unit.0 as i32, ai as i32, Vec::new()),
                Effect::ClearCounter => (event_kind::CLEAR_COUNTER, 0, 0, Vec::new()),
                Effect::Alert { level } => (event_kind::ALERT, level as i32, 0, Vec::new()),
                Effect::Attack { unit } => (event_kind::ATTACK, unit.0 as i32, 0, Vec::new()),
                Effect::FlashHud { slot, duration_ticks } => (
                    event_kind::FLASH_HUD,
                    slot as i32,
                    duration_ticks as i32,
                    Vec::new(),
                ),
            };
            let event_id = self.alloc_event_id();
            events.push(WorldEvent {
                event_id,
                server_tick,
                kind,
                object: ObjectRef::invalid(),
                x: 0,
                z: 0,
                alt: 0,
                a,
                b,
                payload,
            });
        }
        events
    }

    /// Construct a complete baseline and seed change suppression with it.
    /// Construction-time lifecycle/sound effects predate tick zero and are
    /// consumed without being projected because the baseline already carries
    /// the constructed world.
    pub fn project_baseline(
        &mut self,
        sim: &mut Sim,
        epoch: u32,
        server_tick: u64,
        input_frontiers: &[(u32, u32)],
    ) -> WorldBaseline {
        self.baseline_id = self.baseline_id.wrapping_add(1).max(1);
        let _ = sim.objects.take_lifecycle_events();
        let _ = sim.drain_positional_sound_events();
        let _ = sim.drain_direct_voice_events();
        let _ = sim.drain_effects();
        let objects = Self::project_objects(sim, server_tick);
        self.objects.seed(objects.iter());
        let lanes = Self::project_lanes(sim, server_tick, input_frontiers);
        let mut objective_lanes = [0i32; 64];
        for (index, lane) in objective_lanes.iter_mut().enumerate() {
            *lane = sim.objective_lane(cg_mission::UnitRef(index as u32));
        }
        WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch,
            baseline_id: self.baseline_id,
            server_tick,
            wind: Wind {
                vector_x: sim.wind.vector_x,
                vector_z: sim.wind.vector_z,
                direction: sim.wind.direction,
                strength: sim.wind.strength,
                jitter: sim.wind.jitter,
                rng: sim.wind.rng,
            },
            objects,
            lanes,
            objective_lanes,
            mission: Self::project_mission(sim),
        }
    }

    /// Project a complete recovery snapshot for one client without advancing
    /// the server-wide baseline generation or rewriting object suppression.
    /// Every object row is present, so the requester receives the current
    /// state even for entries whose one-time delta was lost; unchanged-object
    /// suppression for the shared stream remains anchored to the broadcast
    /// baseline id carried in this snapshot.
    pub fn project_recovery_baseline(
        &self,
        sim: &Sim,
        epoch: u32,
        server_tick: u64,
        input_frontiers: &[(u32, u32)],
    ) -> WorldBaseline {
        let objects = Self::project_objects(sim, server_tick);
        let lanes = Self::project_lanes(sim, server_tick, input_frontiers);
        let mut objective_lanes = [0i32; 64];
        for (index, lane) in objective_lanes.iter_mut().enumerate() {
            *lane = sim.objective_lane(cg_mission::UnitRef(index as u32));
        }
        WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch,
            baseline_id: self.baseline_id,
            server_tick,
            wind: Wind {
                vector_x: sim.wind.vector_x,
                vector_z: sim.wind.vector_z,
                direction: sim.wind.direction,
                strength: sim.wind.strength,
                jitter: sim.wind.jitter,
                rng: sim.wind.rng,
            },
            objects,
            lanes,
            objective_lanes,
            mission: Self::project_mission(sim),
        }
    }

    /// Project the incremental state for one update tick. `events` must be
    /// the already-drained stable-id events for this tick. Object entries are
    /// complete states; unchanged entries are suppressed coarsely by the
    /// canonical wire signature.
    /// Project the incremental state for one update tick. Player-owned
    /// objects are never suppressed: ownship rebasing requires an object
    /// sample at exactly the lane's server tick, and a hovering/landed
    /// helicopter can otherwise satisfy the exact-change suppression
    /// signature for several update ticks in a row.
    pub fn project_delta(
        &mut self,
        sim: &Sim,
        epoch: u32,
        server_tick: u64,
        events: Vec<WorldEvent>,
        input_frontiers: &[(u32, u32)],
    ) -> WorldDelta {
        self.update_seq = self.update_seq.wrapping_add(1);
        let player_indices: std::collections::HashSet<u32> = sim
            .player_slots
            .iter()
            .filter_map(|lane| lane.object)
            .map(|id| id.index)
            .collect();
        let projected = Self::project_objects(sim, server_tick);
        self.objects.retain_current(projected.iter());
        let objects = projected
            .into_iter()
            .filter(|object| player_indices.contains(&u32::from(object.index)) || self.objects.observe(object))
            .collect();
        WorldDelta {
            codec_version: CODEC_VERSION,
            epoch,
            update_seq: self.update_seq,
            server_tick,
            baseline_id: self.baseline_id,
            flags: WORLD_DELTA_FLAG_HEARTBEAT,
            objects,
            lanes: Self::project_lanes(sim, server_tick, input_frontiers),
            events,
            mission: Self::project_mission(sim),
        }
    }

    /// Project a supplementary same-tick spawn update for newly allocated
    /// ordnance. This is deliberately not a coherent world snapshot: lanes and
    /// the remote interpolation clock remain owned by the six-tick heartbeat
    /// stream, while fast short-lived ordnance receives one complete authoritative
    /// sample as early as transport permits. Entries still participate in the
    /// ordinary change detector so the next heartbeat does not duplicate an
    /// unchanged spawn state, and output-drop recovery uses the same
    /// forget-and-reemit path as regular transforms.
    pub fn project_ordnance_spawn_delta(
        &mut self,
        sim: &Sim,
        epoch: u32,
        server_tick: u64,
        ordnance_spawns: &[ObjectRef],
        events: Vec<WorldEvent>,
    ) -> Option<WorldDelta> {
        let mut seen = HashSet::new();
        let mut objects = Vec::new();
        for spawn in ordnance_spawns {
            if spawn.valid == 0 || !seen.insert((spawn.index, spawn.generation)) {
                continue;
            }
            let Some(id) = spawn.to_object_id() else {
                continue;
            };
            let Some(object) = sim.objects.get(id) else {
                continue;
            };
            let state = Self::project_object(sim, id.index, object, server_tick);
            self.objects.observe(&state);
            objects.push(state);
        }
        if objects.is_empty() {
            return None;
        }
        self.update_seq = self.update_seq.wrapping_add(1);
        Some(WorldDelta {
            codec_version: CODEC_VERSION,
            epoch,
            update_seq: self.update_seq,
            server_tick,
            baseline_id: self.baseline_id,
            flags: WORLD_DELTA_FLAG_ORDNANCE_PRIORITY,
            objects,
            lanes: Vec::new(),
            events,
            mission: Self::project_mission(sim),
        })
    }

    /// Project a supplementary same-tick lane update. Fire-control desired
    /// lanes refresh on the oracle's visibility/scan quanta; waiting for the
    /// phase-misaligned six-tick object heartbeat adds avoidable latency to
    /// client-side cannon/rocket servo prediction. Player object entries ride
    /// beside the lanes because ownship rebasing deliberately requires an
    /// exact-tick object/lane pair. This is still not a coherent object-world
    /// snapshot: non-player objects, events, suppression ownership, and the
    /// remote interpolation clock remain with the heartbeat stream.
    pub fn project_lane_priority_delta(
        &mut self,
        sim: &Sim,
        epoch: u32,
        server_tick: u64,
        input_frontiers: &[(u32, u32)],
        lane_indices: &[usize],
    ) -> WorldDelta {
        self.update_seq = self.update_seq.wrapping_add(1);
        let mut objects = Vec::new();
        for &lane_index in lane_indices {
            let Some(lane) = sim.player_slots.get(lane_index) else {
                continue;
            };
            let Some(object_id) = lane.object else {
                continue;
            };
            let Some(object) = sim.objects.get(object_id) else {
                continue;
            };
            let state = Self::project_object(sim, object_id.index, object, server_tick);
            self.objects.observe(&state);
            objects.push(state);
        }
        let lanes = Self::project_lanes(sim, server_tick, input_frontiers)
            .into_iter()
            .filter(|lane| lane_indices.contains(&(lane.lane as usize)))
            .collect();
        WorldDelta {
            codec_version: CODEC_VERSION,
            epoch,
            update_seq: self.update_seq,
            server_tick,
            baseline_id: self.baseline_id,
            flags: WORLD_DELTA_FLAG_LANE_PRIORITY,
            objects,
            lanes,
            events: Vec::new(),
            mission: Self::project_mission(sim),
        }
    }

    pub fn change_detector_len(&self) -> usize {
        self.objects.len()
    }

    /// Roll forward suppression recovery after an unsent datagram batch.
    pub fn forget_object_entries<'a>(&mut self, objects: impl IntoIterator<Item = &'a ObjectState>) {
        self.objects.forget_entries(objects);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_core::object::{object_flags, Behavior};

    fn test_object(behavior: Behavior, x: i64, z: i64) -> cg_core::Object {
        cg_core::Object {
            generation: 0,
            alive: true,
            behavior,
            unit: None,
            x,
            z,
            alt: 0,
            flags: 0x23,
            damage: 0,
            hull: 100,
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

    fn spawn_test_player(sim: &mut Sim) -> ObjectId {
        let mut object = test_object(Behavior::Helicopter, 0, 0);
        object.unit = Some(cg_mission::UnitRef(15));
        object.flags = 0xb3;
        object.hull = 500;
        let id = sim.objects.spawn_player(object);
        sim.player = Some(id);
        id
    }

    fn install_flat_flight(sim: &mut Sim) {
        sim.flight = Some(cg_core::sim::FlightServices {
            tuning: cg_core::FlightTuning::oracle(),
            sin_table: cg_core::SinTable::new(),
            terrain_height: Box::new(|_, _| 0),
            terrain_character: Some(Box::new(|_, _| 0)),
        });
    }

    fn object(x: i32, hull: i64) -> ObjectState {
        ObjectState {
            server_tick: 1,
            index: 20,
            generation: 3,
            behavior: 3,
            alive: 1,
            lifecycle: 1,
            unit: 0,
            type_index: 2,
            flags: object_flags::VALID,
            hull,
            damage: 0,
            age: 0,
            x,
            z: 0,
            alt: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            collision_extents: [0; 4],
            visual_ai: [0; 8],
            visual_target: ObjectRef::invalid(),
            effect_ordnance: 0,
            paint: 0,
            ordnance_owner_slot: -1,
            route: 0,
            control_state: 0,
            sound_number: 0,
            sound_range_class: 0,
            sound_base_pitch: 0,
        }
    }

    #[test]
    fn change_suppression_ignores_server_tick_but_detects_state() {
        let mut detector = ObjectChangeDetector::default();
        let first = object(10, 100);
        assert!(detector.observe(&first));
        let mut later = first.clone();
        later.server_tick = 99;
        assert!(!detector.observe(&later), "tick alone must not invalidate suppression");
        let moved = object(11, 100);
        assert!(detector.observe(&moved));
        let damaged = object(11, 99);
        assert!(detector.observe(&damaged));
    }

    #[test]
    fn seeded_entries_are_not_reemitted() {
        let first = object(10, 100);
        let mut detector = ObjectChangeDetector::default();
        detector.seed([&first]);
        assert!(!detector.observe(&first));
        assert_eq!(detector.len(), 1);
    }

    #[test]
    fn forgotten_entries_reemit_and_stale_generations_are_retained_out() {
        let first = object(10, 100);
        let mut detector = ObjectChangeDetector::default();
        detector.seed([&first]);
        detector.forget_entries([&first]);
        assert!(detector.observe(&first), "a dropped complete state must be re-emitted");

        let mut reused = first.clone();
        reused.generation = 4;
        detector.retain_current([&reused]);
        assert_eq!(detector.len(), 0, "stale generation signature must be retained out");
        assert!(detector.observe(&reused));
        assert_eq!(detector.len(), 1);
    }

    #[test]
    fn structure_animation_frame_projects_in_visual_ai_lane() {
        let mut sim = Sim::new();
        let structure = test_object(Behavior::Structure, 0, 0);
        let structure_id = sim.objects.spawn(structure);
        sim.register_object_type(
            structure_id,
            cg_core::sim::ObjectTypeRegistration::unregistered(cg_mission::MoveFamily::Fuel),
        );
        sim.configure_object_move_behavior(structure_id, "FUEL", Some(0), Some(5), Some(8));
        for _ in 0..4 {
            sim.step(&cg_core::sim::SimInputs::default());
        }

        let object = sim.objects.get(structure_id).expect("structure remains live");
        let projected = WorldProjection::project_object(&sim, structure_id.index, object, 0);
        assert_eq!(projected.visual_ai[VISUAL_AI_STRUCTURE_ANIMATION_FRAME], 1);
    }

    #[test]
    fn drain_events_projects_farp_service_as_positional_sound() {
        let units_per_foot = 0x15555i64;
        let mut sim = Sim::new();
        install_flat_flight(&mut sim);
        let player = spawn_test_player(&mut sim);
        let pad_collision = cg_core::sim::CollisionProfile {
            coarse_radius: 50 * units_per_foot,
            horizontal_radius: 50 * units_per_foot,
            lower_extent: -2 * units_per_foot,
            upper_extent: 2 * units_per_foot,
            half_length: 50 * units_per_foot,
            half_width: 50 * units_per_foot,
        };
        let mut pad = test_object(Behavior::Structure, 0, 0);
        pad.flags |= object_flags::LANDABLE;
        let pad_id = sim.objects.spawn(pad);
        let mut registration = cg_core::sim::ObjectTypeRegistration::unregistered(cg_mission::MoveFamily::Other);
        registration.flags = 0x23;
        registration.hit_points = 100;
        registration.object_class = 6;
        registration.collision = pad_collision;
        registration.upper_extent = pad_collision.upper_extent;
        sim.register_object_type(pad_id, registration);
        sim.init_player_slots(&[player], 0);
        if let Some(player_object) = sim.objects.get_mut(player) {
            player_object.alt = 2 * units_per_foot - player_object.dynamics.gear_offset as i64;
        }
        sim.weapon_capacity = cg_core::WeaponStores::default();
        sim.player_slots[0].weapon_capacity = cg_core::WeaponStores::default();
        sim.player_slots[0].weapons = cg_core::WeaponStores::default();
        sim.player_slots[0].weapons.cannon = 495;
        sim.tick = 7;
        sim.step_multiplayer(&[[0, 0, 0, 0x80, 0, 0, 0, 0]]);
        assert!(sim.player_slot_rearm_service_pulse(0));

        let mut projection = WorldProjection::default();
        let server_tick = sim.tick as u64;
        let events = projection.drain_events(&mut sim, server_tick);
        let report = events
            .iter()
            .find(|event| event.kind == event_kind::POSITIONAL_SOUND && event.a == 14)
            .expect("lane service pulse projects one WARNLOCK positional sound");
        assert_eq!(report.b, 5);
        assert_eq!(report.object, ObjectRef::new(player.index, player.generation));
        assert_eq!(report.x, 0);
        assert_eq!(report.z, 0);
    }

    #[test]
    fn drain_events_projects_player_cannon_sound_with_firing_object_source() {
        let mut sim = Sim::new();
        install_flat_flight(&mut sim);
        let slot0 = spawn_test_player(&mut sim);
        let slot1 = spawn_test_player(&mut sim);
        sim.init_player_slots(&[slot0, slot1], 0);
        sim.tick = 7;
        let fire_record: [u8; 8] = [0, 0, 0, 0, 0x01, 0, 0x80, 0x80];
        let neutral_record: [u8; 8] = [0, 0, 0, 0, 0, 0, 0, 0x80];
        sim.step_multiplayer(&[fire_record, neutral_record]);

        let mut projection = WorldProjection::default();
        let server_tick = sim.tick as u64;
        let events = projection.drain_events(&mut sim, server_tick);
        let report = events
            .iter()
            .find(|event| event.kind == event_kind::POSITIONAL_SOUND && event.a == 12)
            .expect("player cannon acceptance projects a CANNON.WAV positional report");
        assert_eq!(report.b, 2);
        assert_eq!(report.object, ObjectRef::new(slot0.index, slot0.generation));
    }

    #[test]
    fn ordnance_spawn_priority_delta_projects_complete_state_once() {
        let mut sim = Sim::new();
        let mut shot = test_object(Behavior::Bullet, 123, 456);
        shot.vx = 0x1000;
        let shot_id = sim.objects.spawn(shot);
        let mut projection = WorldProjection::default();
        let spawn = ObjectRef::new(shot_id.index, shot_id.generation);
        let delta = projection
            .project_ordnance_spawn_delta(&sim, 4, 31, &[spawn], Vec::new())
            .expect("spawned ordnance projects a priority delta");
        assert_eq!(delta.flags & WORLD_DELTA_FLAG_ORDNANCE_PRIORITY, WORLD_DELTA_FLAG_ORDNANCE_PRIORITY);
        assert_eq!(delta.update_seq, 1);
        assert!(delta.lanes.is_empty(), "priority fragments are not lane snapshots");
        assert_eq!(delta.objects.len(), 1);
        assert_eq!(delta.objects[0].index as u32, shot_id.index);
        assert_eq!(delta.objects[0].x, 123);
        assert_eq!(delta.objects[0].z, 456);
        assert_eq!(delta.objects[0].vx, 0x1000);
        assert!(
            !projection.objects.observe(&delta.objects[0]),
            "the priority projection seeds ordinary change suppression"
        );
    }

    #[test]
    fn lane_priority_delta_projects_lanes_and_exact_tick_player_objects() {
        let mut sim = Sim::new();
        let player = spawn_test_player(&mut sim);
        sim.init_player_slots(&[player], 0);
        sim.player_slots[0].active_waypoint = 2;
        let mut projection = WorldProjection::default();
        let delta = projection.project_lane_priority_delta(&sim, 4, 31, &[(5, 4)], &[0]);
        assert_eq!(delta.flags & WORLD_DELTA_FLAG_LANE_PRIORITY, WORLD_DELTA_FLAG_LANE_PRIORITY);
        assert_eq!(delta.flags & WORLD_DELTA_FLAG_HEARTBEAT, 0);
        assert_eq!(delta.update_seq, 1);
        assert_eq!(delta.objects.len(), 1, "ownship rebasing needs exact-tick player objects");
        assert_eq!(delta.objects[0].server_tick, 31);
        assert_eq!(delta.objects[0].index as u32, player.index);
        assert!(delta.events.is_empty());
        assert_eq!(delta.lanes.len(), 1);
        assert_eq!(delta.lanes[0].server_tick, 31);
        assert_eq!(delta.lanes[0].active_waypoint, 2);
        assert_eq!(delta.lanes[0].continuous_input_seq_applied, 5);
        assert_eq!(delta.lanes[0].edge_input_seq_applied, 4);
        assert_eq!(projection.change_detector_len(), 1, "player-object priority projection shares ordinary suppression state");
    }
}
