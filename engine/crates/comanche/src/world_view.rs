//! Conversion from the authoritative network replica into the same
//! typed `MissionView` consumed by local single-player presentation.
//!
//! This module is the thin-client counterpart of `MissionView::from_sim`:
//! it constructs owned presentation data only. It never writes into a
//! `cg_core::Sim`, never resolves gameplay locally, and treats the server
//! projection as the sole authority for object, lane, weapon, damage, and
//! mission state. Incomplete presentation channels are explicit neutral
//! values rather than guessed gameplay state.

use crate::mission_session::{MissionView, PresentationEvents, ViewObject};
use crate::prediction::OwnshipPredictor;
use crate::replica::{object_from_wire, Replica};
use cg_core::sim::{
    AircraftAiState, AircraftMoveVerb, CollisionProfile, DirectVoiceEvent, GroundAiState,
    GroundMoveVerb, LandingCue, MissileState, ObjectSoundLoop, OwnerTargetTracking,
    PlayerKillStats, PlayerSlotState, PositionalSoundEvent, PositionalSoundSpec, TargetMemory,
    WingmanTeamState,
};
use cg_core::{WeaponSlot, WeaponStores};
use cg_netproto::{
    effect_ordnance_frame, effect_ordnance_role, event_kind, WorldEvent, LaneState,
    ObjectState, VISUAL_AI_STRUCTURE_ANIMATION_FRAME,
};

fn object_key(index: u32, generation: u32) -> u64 {
    ((index as u64) << 32) | generation as u64
}

fn stores_from_wire(values: [u32; 8]) -> WeaponStores {
    WeaponStores {
        cannon: i64::from(values[0]),
        rockets: i64::from(values[1]),
        stingers: i64::from(values[2]),
        hellfires: i64::from(values[3]),
        artillery: i64::from(values[4]),
        wingmen: i64::from(values[5]),
        sidewinders: i64::from(values[6]),
        coax: i64::from(values[7]),
    }
}

fn weapon_from_wire(value: u8) -> WeaponSlot {
    WeaponSlot::from_index(usize::from(value)).unwrap_or(WeaponSlot::Cannon)
}

fn memory_from_wire(lane: &LaneState) -> TargetMemory {
    let mut memory = TargetMemory::new();
    for (out, wire) in memory.slots.iter_mut().zip(lane.target_memory.iter()) {
        out.id = wire.target.to_object_id();
        out.weight = wire.weight;
        // The wire lanes are canonical x/z/alt, while cg-core target-memory
        // triples use the simulation/HUD acquisition order `(x, alt, z)`.
        out.position = (i64::from(wire.x), i64::from(wire.alt), i64::from(wire.z));
        out.valid = wire.valid != 0;
    }
    memory.valid_count = lane.target_memory_valid_count;
    memory.active = usize::from(lane.target_memory_active);
    memory.presentation_countdown = lane.target_memory_countdown;
    memory
}

fn lane_kill_stats(values: [u32; 7]) -> PlayerKillStats {
    PlayerKillStats {
        mission_objectives: values[0],
        targets: values[1],
        others: values[2],
        neutral: values[3],
        fratricide: values[4],
        player_kills: values[5],
        deaths: values[6],
    }
}

fn slot_state_from_wire(lane: &LaneState) -> PlayerSlotState {
    PlayerSlotState {
        object: lane.object.to_object_id(),
        control_record: None,
        weapons: stores_from_wire(lane.weapons),
        weapon_capacity: stores_from_wire(lane.weapon_capacity),
        selected_weapon: weapon_from_wire(lane.selected_weapon),
        current_target: lane.current_target.to_object_id(),
        previous_target: lane.previous_target.to_object_id(),
        tm_memory_mode: lane.targeting_mode_bits & (1 << 0) != 0,
        tm_priority_mode: lane.targeting_mode_bits & (1 << 1) != 0,
        tm_memory_scan_pending: lane.targeting_mode_bits & (1 << 2) != 0,
        queued_target_scans: lane.queued_target_scans,
        queued_waypoint_cycles: lane.queued_waypoint_cycles,
        active_waypoint: usize::from(lane.active_waypoint),
        target_memory: memory_from_wire(lane),
        owner_target_tracking: OwnerTargetTracking {
            x: i64::from(lane.tracking_x),
            z: i64::from(lane.tracking_z),
            y: i64::from(lane.tracking_alt),
            valid: lane.tracking_valid,
        },
        fire_quanta: lane.fire_quanta,
        cannon_signature_timer: lane.cannon_signature_timer,
        signature_suppression_countdown: lane.signature_suppression_countdown,
        signature_suppression_pending: lane.signature_suppression_pending != 0,
        efams: lane.efams != 0,
        stores_rail: lane.stores_rail,
        rail_animating: lane.rail_animating != 0,
        rail_reversing: lane.rail_reversing != 0,
        pending_hardpoint: (lane.pending_hardpoint != 255)
            .then(|| weapon_from_wire(lane.pending_hardpoint)),
        hardpoint_counter: u32::from(lane.hardpoint_counter),
        // Wire lane state does not carry the platform selection yet; the
        // Comanche placeholder is presentation-only here.
        vehicle: cg_core::VehicleProfile::COMANCHE,
        platform: cg_core::PlayerPlatform::COMANCHE,
    }
}

fn controls_from_wire(low: i32, high: i32) -> cg_core::OracleControlFrame {
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&low.to_le_bytes());
    bytes[4..].copy_from_slice(&high.to_le_bytes());
    cg_core::OracleControlFrame::new(bytes)
}

fn aircraft_ai_from_wire(state: &ObjectState) -> Option<AircraftAiState> {
    if !matches!(
        state.behavior,
        value if value == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Helicopter)
            || value == cg_netproto::behavior_to_wire(cg_core::object::Behavior::FixedWing)
    ) {
        return None;
    }
    if state.visual_ai.iter().all(|value| *value == 0) && state.visual_target.valid == 0 {
        return None;
    }
    let move_verb = if state.behavior == cg_netproto::behavior_to_wire(cg_core::object::Behavior::FixedWing) {
        AircraftMoveVerb::Wing
    } else {
        AircraftMoveVerb::Helo
    };
    let ammo_packed = state.visual_ai[4];
    Some(AircraftAiState::presentation_snapshot(
        move_verb,
        state.visual_ai[0] as u8,
        state.visual_ai[1] as u8,
        controls_from_wire(state.visual_ai[2], state.visual_ai[3]),
        state.visual_target.to_object_id(),
        [
            (ammo_packed & u8::MAX as i32) as u8,
            ((ammo_packed >> 8) & u8::MAX as i32) as u8,
            ((ammo_packed >> 16) & u8::MAX as i32) as u8,
        ],
        state.visual_ai[5] as u32,
        state.visual_ai[6],
        (state.visual_ai[7] & u8::MAX as i32) as u8,
        ((state.visual_ai[7] >> 8) & u8::MAX as i32) as u8,
    ))
}

fn ground_ai_from_wire(state: &ObjectState) -> Option<GroundAiState> {
    if state.behavior != cg_netproto::behavior_to_wire(cg_core::object::Behavior::Vehicle) {
        return None;
    }
    if state.visual_ai.iter().all(|value| *value == 0) && state.visual_target.valid == 0 {
        return None;
    }
    Some(GroundAiState::presentation_snapshot(
        // The move-verb family is gameplay decision state and deliberately
        // not projected. Presentation reads only the typed articulation
        // lanes, which are variant-independent, so the reconstruction uses
        // the generic wheeled chassis verb as a type carrier.
        GroundMoveVerb::Trck,
        state.visual_ai[0] as u8,
        state.visual_ai[1] as u8,
        state.visual_target.to_object_id(),
        state.visual_ai[2] as u32,
        state.visual_ai[3] as u32,
        state.visual_ai[4] as u32,
        state.visual_ai[5],
        state.visual_ai[6],
    ))
}

fn missile_from_wire(state: &ObjectState) -> Option<MissileState> {
    if !matches!(
        state.behavior,
        value if value == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Hellfire)
            || value == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Stinger)
    ) {
        return None;
    }
    Some(MissileState {
        own_target: i64::from(state.visual_ai[0]),
        owner: i64::from(state.visual_ai[1]),
        guidance_range: i64::from(state.visual_ai[2]),
        half_range: i64::from(state.visual_ai[3]),
        loft_bias: i64::from(state.visual_ai[4]),
        desired_pitch: state.visual_ai[5],
        desired_yaw: state.visual_ai[6] as u32,
        sidewinder: state.visual_ai[7] & 1 != 0,
        beam_rider: state.visual_ai[7] & 2 != 0,
    })
}

fn collision_from_wire(state: &ObjectState) -> CollisionProfile {
    let horizontal = i64::from(state.collision_extents[1]);
    CollisionProfile {
        coarse_radius: i64::from(state.collision_extents[0]),
        horizontal_radius: horizontal,
        lower_extent: i64::from(state.collision_extents[2]),
        upper_extent: i64::from(state.collision_extents[3]),
        // The wire format carries only the four oracle extents; oriented
        // box facts degrade to the cylinder square until the protocol
        // grows lanes for them.
        half_length: horizontal,
        half_width: horizontal,
    }
}

fn sound_loop_from_wire(state: &ObjectState) -> Option<ObjectSoundLoop> {
    (state.sound_range_class != 0).then_some(ObjectSoundLoop {
        sound_number: state.sound_number,
        range_class: state.sound_range_class,
        base_pitch: state.sound_base_pitch,
    })
}

fn apply_prediction_visual_error(
    object: &mut cg_core::Object,
    error: crate::prediction::PredictionVisualError,
) {
    object.x += i64::from(error.x);
    object.z += i64::from(error.z);
    object.alt += i64::from(error.alt);
    object.pitch = object.pitch.wrapping_add(error.pitch as u32);
    object.yaw = object.yaw.wrapping_add(error.yaw as u32);
    object.roll = object.roll.wrapping_add(error.roll as u32);
}

fn view_object_from_wire(
    state: &ObjectState,
    ownship_override: Option<cg_core::Object>,
) -> Option<ViewObject> {
    let object = ownship_override.or_else(|| object_from_wire(state))?;
    let sound_loop = sound_loop_from_wire(state);
    let missile_state = missile_from_wire(state);
    let structure_animation_frame = if matches!(
        state.behavior,
        value if value == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Structure)
            || value == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Windsock)
    ) {
        state.visual_ai[VISUAL_AI_STRUCTURE_ANIMATION_FRAME] as u8
    } else {
        0
    };
    Some(ViewObject {
        index: u32::from(state.index),
        generation: state.generation,
        object,
        type_index: (state.type_index != u32::MAX).then_some(state.type_index),
        collision: collision_from_wire(state),
        ground_ai: ground_ai_from_wire(state),
        aircraft_ai: aircraft_ai_from_wire(state),
        paint: state.paint,
        ordnance_owner: (state.ordnance_owner_slot >= 0).then_some(state.ordnance_owner_slot as u32),
        sound_loop,
        missile_state,
        // Retired guidance residue is a consume-once sim-side presentation
        // channel. Lifecycle events already retire the replica slot, so the
        // network view does not reconstruct parallel-array residue.
        retired_missile_state: None,
        effect_role: effect_ordnance_role(state.effect_ordnance),
        effect_frame: effect_ordnance_frame(state.effect_ordnance),
        structure_animation_frame,
    })
}

fn decode_sound_name(payload: &[u8]) -> Option<cg_mission::SoundName> {
    let bytes: &[u8; 12] = payload.get(..12)?.try_into().ok()?;
    Some(cg_mission::SoundName(*bytes))
}

/// Convert stable-ID network events into the same typed presentation event
/// queues local play drains from `Sim`. Authority-mutating trigger effects
/// (group destruction, route/AI writes, counter state) are deliberately not
/// reconstructed: the server already applied them and their results arrive
/// in object/mission state. Lifecycle object removal is handled by the
/// replica before events reach this conversion.
pub(crate) fn presentation_events_from_wire(events: &[WorldEvent]) -> PresentationEvents {
    let mut out = PresentationEvents::default();
    for event in events {
        match event.kind {
            event_kind::POSITIONAL_SOUND => {
                out.positional_sounds.push(PositionalSoundEvent {
                    spec: PositionalSoundSpec {
                        sound_number: event.a as u8,
                        range_class: event.b as u8,
                    },
                    x: i64::from(event.x),
                    z: i64::from(event.z),
                    alt: i64::from(event.alt),
                    source: event.object.to_object_id(),
                });
            }
            event_kind::DIRECT_VOICE => {
                let voice = match event.a {
                    1 => Some(DirectVoiceEvent::ArtilleryLaunchReport),
                    2 => Some(DirectVoiceEvent::WingmanHandoffAcknowledge),
                    _ => None,
                };
                if let Some(voice) = voice {
                    out.direct_voices.push(voice);
                }
            }
            event_kind::TRIGGER_TEXT => out.effects.push(cg_mission::Effect::Text { id: i64::from(event.a) }),
            event_kind::TRIGGER_SOUND => {
                if let Some(asset) = decode_sound_name(&event.payload) {
                    out.effects.push(cg_mission::Effect::PlaySound {
                        asset,
                        trigger: event.b != 0,
                    });
                }
            }
            event_kind::ALERT => out.effects.push(cg_mission::Effect::Alert { level: i64::from(event.a) }),
            event_kind::FLASH_HUD => out.effects.push(cg_mission::Effect::FlashHud {
                slot: i64::from(event.a),
                duration_ticks: i64::from(event.b),
            }),
            _ => {}
        }
    }
    out
}

/// Build the complete presentation snapshot from the network replica and
/// the local ownship predictor. `local_lane` is the sorted sim lane index
/// used by the session topology. Mission-static data that the world
/// projection intentionally does not repeat (route positions, capture
/// radius, local flight-assist configuration, enhancement selection, and
/// the aircraft/theater hardpoint geometry) comes from the verified mission
/// bundle/host setup and is presentation configuration, not guessed gameplay
/// state.
pub(crate) fn mission_view_from_replica(
    replica: &Replica,
    predictor: &OwnshipPredictor,
    local_lane: u8,
    player_waypoints: Vec<(i64, i64)>,
    waypoint_capture_radius: i64,
    hover_hold_assist: bool,
    enhanced_rockets: bool,
    vehicle: cg_core::VehicleProfile,
    player_theater: cg_mission::Theater,
    events: PresentationEvents,
) -> MissionView {
    let ownship_index = replica
        .lane(local_lane)
        .and_then(|lane| lane.object.to_object_id())
        .map(|id| id.index as u16);
    let mut objects = Vec::new();
    let mut launcher_missiles = std::collections::HashMap::new();
    let mut object_sound_loops = std::collections::HashMap::new();
    // Remote objects obey the twelve-tick interpolation horizon, including
    // the rule that a delta-spawned entity does not exist before its first
    // authoritative sample. Ownship is different: it is predicted locally
    // (both platforms - ground prediction integrates the shared drive and
    // chassis math) and must never disappear behind the remote spawn horizon
    // after a respawn. Keep the newest ownship wire entry as metadata
    // carrier, then replace its object state with the predictor below.
    let mut object_states = replica.interpolated_objects(ownship_index);
    if let Some(index) = ownship_index {
        if let Some(state) = replica.object_state(index) {
            object_states.push(state.clone());
        }
    }
    for state in object_states {
        let is_ownship = Some(state.index) == ownship_index;
        let ownship_override = if is_ownship {
            predictor.predicted_object().cloned().map(|mut object| {
                apply_prediction_visual_error(&mut object, predictor.visual_error());
                object
            })
        } else {
            None
        };
        let has_ownship_override = ownship_override.is_some();
        let Some(mut entry) = view_object_from_wire(&state, ownship_override) else {
            continue;
        };
        // Player objects are not NPC aircraft-AI rows, but every occupied
        // player lane carries the complete authoritative helicopter dynamics
        // needed by prediction. Remote player presentation needs the same
        // articulation state: without this merge the network object conversion
        // resets gear/rotor/lift channels to defaults and the COMA plot shows
        // an inert airframe. Predicted ownship already carries newer chased
        // servo state; the lane remains the fallback before prediction has
        // rebased. The lane object reference is part of entity identity, so
        // generation must match as well as slot index.
        let player_lane = replica.lanes.values().find(|lane| {
            lane.object
                .to_object_id()
                .is_some_and(|id| id.index as u16 == state.index && id.generation == state.generation)
        });
        if let Some(lane) = player_lane {
            if !is_ownship || !has_ownship_override {
                entry.object.dynamics = lane.dynamics.into();
            }
        }
        if entry.aircraft_ai.is_none() && player_lane.is_some() {
            // COMA's object plot consumes the stores articulation rail from
            // AircraftAiState even though that rail is player-lane state in
            // the sim. Reconstruct only that presentation rail; no targeting
            // or gameplay decision is inferred here.
            let lane = player_lane.expect("checked above");
            entry.aircraft_ai = Some(AircraftAiState::presentation_snapshot(
                AircraftMoveVerb::Helo,
                0,
                0,
                cg_core::OracleControlFrame::default(),
                None,
                [0; 3],
                0,
                lane.stores_rail as i32,
                0,
                0,
            ));
        }
        // Predicted ground articulation overrides the replicated turret and
        // steering lanes on the ownship entry. The wire lanes step at the
        // delta cadence and every gun-following camera consumes them, so
        // this is the presentation half of ground client-side prediction:
        // target links, route, and control remain authority state while the
        // servo angles track local input at prediction latency.
        if is_ownship && has_ownship_override {
            if let (Some(existing), Some((steering, desired_yaw, actual_yaw, desired_pitch, actual_pitch))) = (
                entry.ground_ai.as_ref(),
                predictor.predicted_ground_articulation(),
            ) {
                entry.ground_ai = Some(GroundAiState::presentation_snapshot(
                    existing.move_verb,
                    existing.route,
                    existing.control,
                    existing.target,
                    steering,
                    desired_yaw,
                    actual_yaw,
                    desired_pitch,
                    actual_pitch,
                ));
            }
        }
        if let (Some(owner), Some(missile)) = (entry.ordnance_owner, entry.missile_state) {
            launcher_missiles.insert(owner, (entry.index, missile));
        }
        if let Some(sound) = entry.sound_loop {
            object_sound_loops.insert(object_key(entry.index, entry.generation), sound);
        }
        objects.push(entry);
    }
    objects.sort_by_key(|entry| entry.index);

    let max_lane = replica.lanes.keys().copied().max().unwrap_or(0);
    let lane_count = (max_lane as usize + 1).max(usize::from(local_lane) + 1);
    let mut player_slots = Vec::with_capacity(lane_count);
    let mut player_kill_stats = [PlayerKillStats::default(); 10];
    for lane_index in 0..lane_count {
        if let Some(lane) = replica.lane(lane_index as u8) {
            player_slots.push(slot_state_from_wire(lane));
            if lane_index < player_kill_stats.len() {
                player_kill_stats[lane_index] = lane_kill_stats(lane.kill_stats);
            }
        } else {
            player_slots.push(PlayerSlotState {
                object: None,
                control_record: None,
                weapons: WeaponStores::default(),
                weapon_capacity: WeaponStores::default(),
                selected_weapon: WeaponSlot::Cannon,
                current_target: None,
                previous_target: None,
                tm_memory_mode: false,
                tm_priority_mode: false,
                tm_memory_scan_pending: false,
                queued_target_scans: 0,
                queued_waypoint_cycles: 0,
                active_waypoint: 0,
                target_memory: TargetMemory::new(),
                owner_target_tracking: OwnerTargetTracking::default(),
                fire_quanta: 0,
                cannon_signature_timer: 0,
                signature_suppression_countdown: 0,
                signature_suppression_pending: false,
                efams: false,
                stores_rail: 0,
                rail_animating: false,
                rail_reversing: false,
                pending_hardpoint: None,
                hardpoint_counter: 0,
                vehicle: cg_core::VehicleProfile::COMANCHE,
                platform: cg_core::PlayerPlatform::COMANCHE,
            });
        }
    }

    let local = replica.lane(local_lane);
    let local_slot = local.map(slot_state_from_wire);
    let player = local.and_then(|lane| lane.object.to_object_id());
    let enhanced_rocket_solution_point = if enhanced_rockets
        && local_slot
            .as_ref()
            .is_some_and(|lane| lane.selected_weapon == WeaponSlot::Rockets)
    {
        local.and_then(|lane| {
            let player_id = player?;
            let target_id = lane.current_target.to_object_id()?;
            let player_entry = objects.iter().find(|entry| {
                entry.index == player_id.index && entry.generation == player_id.generation
            })?;
            let target_entry = objects.iter().find(|entry| {
                entry.index == target_id.index && entry.generation == target_id.generation
            })?;
            cg_core::sim::enhanced_rocket_solution_point_from_state(
                &vehicle,
                player_theater,
                u32::from(lane.hardpoint_counter),
                &player_entry.object,
                &target_entry.object,
                target_entry.collision,
            )
        })
    } else {
        None
    };
    let mission = replica.mission;
    MissionView {
        tick: replica.newest_server_tick() as i64,
        presentation_clock_tick: replica
            .presentation_clock_server_tick()
            .map(|tick| tick as i64),
        mission_state: mission.mission_state,
        mission_ended: mission.mission_ended != 0,
        wind: replica.wind,
        objects,
        player,
        weapons: local_slot
            .as_ref()
            .map(|lane| lane.weapons)
            .unwrap_or_default(),
        weapon_capacity: local_slot
            .as_ref()
            .map(|lane| lane.weapon_capacity)
            .unwrap_or_default(),
        selected_weapon: local_slot
            .as_ref()
            .map(|lane| lane.selected_weapon)
            .unwrap_or(WeaponSlot::Cannon),
        current_target: local_slot.as_ref().and_then(|lane| lane.current_target),
        previous_target: local_slot.as_ref().and_then(|lane| lane.previous_target),
        enhanced_rocket_solution_point,
        tm_memory_mode: local_slot.as_ref().is_some_and(|lane| lane.tm_memory_mode),
        tm_priority_mode: local_slot.as_ref().is_some_and(|lane| lane.tm_priority_mode),
        target_memory: local_slot
            .as_ref()
            .map(|lane| lane.target_memory.clone())
            .unwrap_or_else(TargetMemory::new),
        owner_target_tracking: local_slot
            .as_ref()
            .map(|lane| lane.owner_target_tracking)
            .unwrap_or_default(),
        stores_rail: local_slot.as_ref().map(|lane| lane.stores_rail).unwrap_or(0),
        efams: local_slot.as_ref().is_some_and(|lane| lane.efams),
        landing_cue: local.and_then(|lane| {
            (lane.landing_cue_valid != 0).then_some(LandingCue {
                horizontal_distance: lane.landing_cue_horizontal_distance,
                effective_radius: lane.landing_cue_effective_radius,
            })
        }),
        // FARP service is authoritative gameplay. Its audible one-shot is
        // carried as a stable positional sound event rather than a sampled
        // lane scalar, so the view scalar remains quiescent here.
        rearm_service_pulse: false,
        player_waypoints,
        highest_waypoint: usize::from(mission.highest_waypoint),
        active_waypoint: local_slot
            .as_ref()
            .map(|lane| lane.active_waypoint)
            .unwrap_or_else(|| usize::from(mission.active_waypoint)),
        waypoint_capture_radius,
        wingman_team_state: match mission.wingman_state {
            0 => WingmanTeamState::Unavailable,
            1 => WingmanTeamState::Down,
            _ => WingmanTeamState::Active,
        },
        last_wingman_order: mission.wingman_order,
        wingman_handoff_target: i64::from(mission.wingman_handoff_target),
        objective_lanes: replica.objective_lanes,
        objectives_remaining: mission.objectives_remaining,
        objectives_destroyed: mission.objectives_destroyed,
        player_kill_stats,
        player_slots,
        local_player_slot: u32::from(local_lane),
        launcher_missiles,
        object_sound_loops,
        hover_hold_assist,
        events,
    }
}

/// One coherent authoritative ownship sample. Every field describes the
/// same authoritative server tick: pose from the object entry at exactly
/// the lane's tick, dynamics and both applied-input frontiers from the lane
/// entry itself. Rebasing from mixed-tick state replays the wrong input
/// window and produces velocity-proportional correction jumps, so callers
/// must retain prediction when no coherent sample is available.
pub(crate) struct AuthoritativeOwnship {
    pub object: cg_core::Object,
    pub server_tick: u64,
    pub continuous_frontier: u32,
    pub edge_frontier: u32,
    /// Ground drivetrain/turret articulation lanes decoded from the wire
    /// object state, present only for vehicle-behavior ownships. Ground
    /// prediction reseeds its servo lanes from these at the rebase boundary
    /// exactly like the object body reseeds from `object`.
    pub ground_seed: Option<crate::prediction::GroundRebaseSeed>,
}

/// Authoritative ownship sample for prediction rebasing. Object entries do
/// not duplicate the lane's large dynamics block, so this combines the two
/// complete wire states at the client boundary — but only when the object
/// entry exists at exactly the lane's server tick. Player objects are
/// never suppressed server-side, so a missing exact-tick entry means its
/// datagram was lost and a later update will provide a coherent pair.
pub(crate) fn authoritative_ownship_from_replica(
    replica: &Replica,
    local_lane: u8,
) -> Option<AuthoritativeOwnship> {
    let lane = replica.lane(local_lane)?;
    let id = lane.object.to_object_id()?;
    let wire = replica.object_state_at_tick(id.index as u16, lane.server_tick)?;
    let mut object = object_from_wire(wire)?;
    object.dynamics = lane.dynamics.into();
    // Ground lanes project the drivetrain/turret servo state into the
    // behavior-polymorphic articulation slots (server projection ground
    // branch): steering, turret angles, and the signed speed lane in slot 7.
    let ground_seed = (wire.behavior
        == cg_netproto::behavior_to_wire(cg_core::object::Behavior::Vehicle))
    .then(|| crate::prediction::GroundRebaseSeed {
        actual_speed: i64::from(wire.visual_ai[7]),
        actual_turn: wire.visual_ai[2],
        desired_turret_yaw: wire.visual_ai[3] as u32,
        actual_turret_yaw: wire.visual_ai[4] as u32,
        desired_turret_pitch: wire.visual_ai[5],
        actual_turret_pitch: wire.visual_ai[6],
        horizontal_radius: i64::from(wire.collision_extents[1]),
    });
    Some(AuthoritativeOwnship {
        object,
        server_tick: lane.server_tick,
        continuous_frontier: lane.continuous_input_seq_applied,
        edge_frontier: lane.edge_input_seq_applied,
        ground_seed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replica::ReplicaApplyOutcome;
    use cg_netproto::{
        ObjectRef, TargetMemorySlot, Wind, WorldBaseline, CODEC_VERSION,
    };

    fn wire_object(behavior: cg_core::object::Behavior) -> ObjectState {
        ObjectState {
            server_tick: 1,
            index: 20,
            generation: 3,
            behavior: cg_netproto::behavior_to_wire(behavior),
            alive: 1,
            lifecycle: 1,
            unit: 0,
            type_index: 2,
            flags: 1,
            hull: 100,
            damage: 0,
            age: 0,
            x: 0,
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
    fn world_view_decodes_structure_animation_frame_lane() {
        let mut wire = wire_object(cg_core::object::Behavior::Structure);
        wire.visual_ai[VISUAL_AI_STRUCTURE_ANIMATION_FRAME] = 7;
        let object = view_object_from_wire(&wire, None).expect("wire structure decodes");
        assert_eq!(object.structure_animation_frame, 7);

        let mut aircraft = wire_object(cg_core::object::Behavior::Helicopter);
        aircraft.visual_ai[VISUAL_AI_STRUCTURE_ANIMATION_FRAME] = 7;
        let object = view_object_from_wire(&aircraft, None).expect("wire aircraft decodes");
        assert_eq!(
            object.structure_animation_frame, 0,
            "aircraft slot 7 is the fire/noise lane"
        );
    }

    fn lane_with_landing_cue() -> LaneState {
        LaneState {
            server_tick: 12,
            lane: 1,
            object: ObjectRef::invalid(),
            weapons: [0; 8],
            weapon_capacity: [0; 8],
            selected_weapon: 0,
            current_target: ObjectRef::invalid(),
            previous_target: ObjectRef::invalid(),
            target_memory: [TargetMemorySlot::default(); 6],
            target_memory_valid_count: 0,
            target_memory_active: 0,
            target_memory_countdown: 0,
            tracking_x: 0,
            tracking_z: 0,
            tracking_alt: 0,
            tracking_valid: 0,
            targeting_mode_bits: 0,
            queued_target_scans: 0,
            queued_waypoint_cycles: 0,
            active_waypoint: 3,
            fire_quanta: 0,
            cannon_signature_timer: 0,
            signature_suppression_countdown: 0,
            signature_suppression_pending: 0,
            efams: 0,
            stores_rail: 0,
            rail_animating: 0,
            rail_reversing: 0,
            pending_hardpoint: 255,
            hardpoint_counter: 0,
            landing_cue_valid: 1,
            landing_cue_horizontal_distance: 123,
            landing_cue_effective_radius: 456,
            dynamics: cg_core::helicopter_dynamics::HelicopterDynamics::default().into(),
            continuous_input_seq_applied: 0,
            edge_input_seq_applied: 0,
            kill_stats: [0; 7],
        }
    }

    #[test]
    fn mission_view_resolves_remote_lane_weapon_state_by_generation() {
        let mut remote_lane = lane_with_landing_cue();
        remote_lane.lane = 0;
        remote_lane.object = ObjectRef::new(0, 7);
        remote_lane.selected_weapon = 3;
        let mut local_lane = lane_with_landing_cue();
        local_lane.lane = 1;
        local_lane.object = ObjectRef::new(1, 2);
        local_lane.selected_weapon = 0;
        let baseline = WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 9,
            baseline_id: 1,
            server_tick: 12,
            wind: Wind::default(),
            objects: Vec::new(),
            lanes: vec![remote_lane, local_lane],
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
        };
        let mut replica = Replica::new(9);
        assert_eq!(replica.apply_baseline(baseline), ReplicaApplyOutcome::Applied);
        let predictor = OwnshipPredictor::new();
        let view = mission_view_from_replica(
            &replica,
            &predictor,
            1,
            Vec::new(),
            0,
            false,
            false,
            cg_core::VehicleProfile::COMANCHE,
            cg_mission::Theater::Green,
            PresentationEvents::default(),
        );

        let remote_id = cg_core::ObjectId { index: 0, generation: 7 };
        let lane = view
            .player_slot_for_object(remote_id)
            .expect("current remote player object resolves to its lane");
        assert_eq!(lane.selected_weapon, cg_core::WeaponSlot::Hellfires);
        assert!(
            view.player_slot_for_object(cg_core::ObjectId { index: 0, generation: 6 })
                .is_none(),
            "a recycled object slot must not inherit the prior generation's lane state"
        );
    }

    #[test]
    fn positional_sound_wire_conversion_preserves_source_object() {
        let source = ObjectRef::new(3, 9);
        let events = presentation_events_from_wire(&[cg_netproto::WorldEvent {
            event_id: 44,
            server_tick: 12,
            kind: event_kind::POSITIONAL_SOUND,
            object: source,
            x: 10,
            z: 20,
            alt: 30,
            a: 7,
            b: 2,
            payload: Vec::new(),
        }]);
        assert_eq!(events.positional_sounds.len(), 1);
        let sound = events.positional_sounds[0];
        assert_eq!(sound.spec.sound_number, 7);
        assert_eq!(sound.spec.range_class, 2);
        assert_eq!(sound.source, source.to_object_id());
    }

    #[test]
    fn world_view_projects_enhanced_rocket_solution_from_replica_lanes() {
        let units_per_foot = 87_381i32;
        let mut ownship = wire_object(cg_core::object::Behavior::Helicopter);
        ownship.server_tick = 12;
        ownship.index = 10;
        ownship.generation = 1;
        ownship.alt = 100 * units_per_foot;
        let mut target = wire_object(cg_core::object::Behavior::Vehicle);
        target.server_tick = 12;
        target.index = 20;
        target.generation = 3;
        target.flags = cg_core::object_flags::GOOD_TEAM_BAD_TARGET;
        target.z = -800 * units_per_foot;
        target.collision_extents = [20 * units_per_foot, 20 * units_per_foot, 0, 10 * units_per_foot];

        let mut local_lane = lane_with_landing_cue();
        local_lane.object = ObjectRef::new(10, 1);
        local_lane.selected_weapon = 1;
        local_lane.current_target = ObjectRef::new(20, 3);
        local_lane.hardpoint_counter = 1;
        local_lane.dynamics.rocket_pitch_offset = 0x0100_0000;
        local_lane.dynamics.rocket_yaw_offset = -0x0020_0000;
        let baseline = WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 9,
            baseline_id: 1,
            server_tick: 12,
            wind: Wind::default(),
            objects: vec![ownship, target],
            lanes: vec![local_lane],
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
        };
        let mut replica = Replica::new(9);
        assert_eq!(replica.apply_baseline(baseline), ReplicaApplyOutcome::Applied);
        let predictor = OwnshipPredictor::new();
        let view = mission_view_from_replica(
            &replica,
            &predictor,
            1,
            Vec::new(),
            0,
            false,
            true,
            cg_core::VehicleProfile::COMANCHE,
            cg_mission::Theater::Green,
            PresentationEvents::default(),
        );
        let player_entry = view
            .objects
            .iter()
            .find(|entry| entry.index == 10)
            .expect("ownship object projected");
        assert_eq!(
            player_entry.object.dynamics.rocket_pitch_offset, 0x0100_0000,
            "lane dynamics must supply the servo state before prediction rebases"
        );
        let target_entry = view
            .objects
            .iter()
            .find(|entry| entry.index == 20)
            .expect("target object projected");
        let expected = cg_core::sim::enhanced_rocket_solution_point_from_state(
            &cg_core::VehicleProfile::COMANCHE,
            cg_mission::Theater::Green,
            1,
            &player_entry.object,
            &target_entry.object,
            target_entry.collision,
        );
        assert_eq!(view.enhanced_rocket_solution_point, expected);
        assert!(
            expected.is_some(),
            "the replica lane/object projection must contain every input needed by the cue"
        );

        let stock_view = mission_view_from_replica(
            &replica,
            &predictor,
            1,
            Vec::new(),
            0,
            false,
            false,
            cg_core::VehicleProfile::COMANCHE,
            cg_mission::Theater::Green,
            PresentationEvents::default(),
        );
        assert_eq!(stock_view.enhanced_rocket_solution_point, None);
    }

    #[test]
    fn world_view_projects_authoritative_landing_cue() {
        let mut replica = Replica::new(9);
        let local_lane = lane_with_landing_cue();
        let mut remote_lane = local_lane.clone();
        remote_lane.lane = 0;
        remote_lane.active_waypoint = 5;
        let baseline = WorldBaseline {
            codec_version: CODEC_VERSION,
            epoch: 9,
            baseline_id: 1,
            server_tick: 12,
            wind: Wind::default(),
            objects: Vec::new(),
            lanes: vec![remote_lane, local_lane],
            objective_lanes: [0; 64],
            mission: cg_netproto::MissionTrailer::default(),
        };
        assert_eq!(replica.apply_baseline(baseline), ReplicaApplyOutcome::Applied);
        let predictor = OwnshipPredictor::new();
        let view = mission_view_from_replica(
            &replica,
            &predictor,
            1,
            Vec::new(),
            0,
            false,
            false,
            cg_core::VehicleProfile::COMANCHE,
            cg_mission::Theater::Green,
            PresentationEvents::default(),
        );
        assert_eq!(
            view.landing_cue,
            Some(LandingCue { horizontal_distance: 123, effective_radius: 456 })
        );
        assert_eq!(view.active_waypoint, 3, "the HUD uses the local lane cursor");
        assert_eq!(view.player_slots[0].active_waypoint, 5);
        assert_eq!(view.player_slots[1].active_waypoint, 3);
        // The authoritative sample tick remains burst-quantized, while the
        // separate presentation cadence clock projects the smooth local
        // server-tick estimate (baseline tick 12 at clock zero here).
        assert_eq!(view.tick, 12);
        assert_eq!(view.presentation_clock_tick, Some(12));

        replica.advance_interpolation_clock();
        let advanced_view = mission_view_from_replica(
            &replica,
            &predictor,
            1,
            Vec::new(),
            0,
            false,
            false,
            cg_core::VehicleProfile::COMANCHE,
            cg_mission::Theater::Green,
            PresentationEvents::default(),
        );
        assert_eq!(advanced_view.tick, 12, "the authoritative sample remains burst-quantized");
        assert_eq!(
            advanced_view.presentation_clock_tick,
            Some(13),
            "presentation cadence advances with the displayed quantum"
        );
    }
}
