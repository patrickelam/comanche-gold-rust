use std::io::Write;
use std::path::Path;

use cg_asset::AssetSource;
use cg_shell::FrameSource;

use crate::asset_stack::build_vfs;
use crate::camera;
use crate::mission_session::MissionSession;
use crate::mission_setup::{build_mission_session_with_tuning, load_mission};
use crate::mission_visuals::newest_ordnance_candidate;
use crate::replay_options::ReplayOptions;
use cg_harness::rec_artifact;

// Oracle native replay cadence, proven by post-input-copy rows at
// 004b7ffe and the layout-5 control-record lane: recording generation
// zero is consumed at mission tick 0 before the first replay integration
// while the record still shows the PLYR-hook constructor state. Generation
// one is consumed after tick 24, and generation G >= 1 after tick
// 12*(G+1). The recording stream feeds the oracle input ring rather than
// the object control array directly: the every-twelfth-step distributor
// at 00451298 merges the staged generation at the next twelfth-step
// boundary, so every generation - including generation zero - first
// affects integration tick 12*(G+2). This one-generation ring delay is
// visible at the C1M4 liftoff: the high-collective generation copied at
// tick 2544 first produces the airborne integrator state at tick 2556.
// Camera bytes install at consumption; only the control bytes wait out
// the ring delay.
const TICKS_PER_GENERATION: i64 = 12;

// Diagnostic-neighborhood radii for replay trace filtering; these are not
// Oracle simulation constants.
const DIAGNOSTIC_NEAR_DYNAMIC_HORIZONTAL_RADIUS: i32 = 9_000_000;
const DIAGNOSTIC_NEAR_DYNAMIC_ALTITUDE_RADIUS: i64 = 4_000_000;

/// Serialize one sim-recorded object lifecycle edge. The arena snapshots the
/// object at the moment the oracle-visible edge occurs - constructor
/// completion for allocations, kill-self residue for retirements - so the
/// event fields match the profiler's breakpoint captures rather than an
/// end-of-tick diff that would include the new object's first behavior tick
/// or lose the retired object's final position.
fn replay_lifecycle_event_line(tick: i64, event: &cg_core::object::ObjectLifecycleEvent) -> String {
    let site = if event.allocated {
        "object_allocated"
    } else {
        "object_retired"
    };
    format!(
        "{{\"kind\":\"object_event\",\"site\":\"{site}\",\"mission_tick\":{tick},\"object\":{{\"index\":{},\"active\":{},\"type_index\":null,\"behavior\":\"{:?}\",\"x\":{},\"z\":{},\"altitude\":{},\"yaw\":{},\"hit_points\":{},\"owner_link\":null}}}}\n",
        event.index,
        if event.flags & cg_core::object_flags::FLAGS_BYTE != 0 { 1 } else { 0 },
        event.behavior,
        event.x,
        event.z,
        event.alt,
        event.yaw,
        event.hull,
    )
}

/// Serialize one positional constructor sound in the scenario-comparator
/// event schema. `source` uses the same keys as oracle object snapshots; the
/// index/type lanes are null because cg-core reports the world position of
/// the constructor event rather than oracle slot identity.
fn replay_positional_sound_line(tick: i64, event: &cg_core::sim::PositionalSoundEvent) -> String {
    format!(
        "{{\"kind\":\"audio_event\",\"site\":\"positional_one_shot\",\"mission_tick\":{tick},\"sound_number\":{},\"range_class\":{},\"source\":{{\"index\":null,\"active\":null,\"type_index\":null,\"x\":{},\"z\":{},\"altitude\":{},\"yaw\":null,\"hit_points\":null,\"owner_link\":null}}}}\n",
        event.spec.sound_number,
        event.spec.range_class,
        event.x,
        event.z,
        event.alt,
    )
}

fn replay_direct_voice_line(tick: i64, event: &cg_core::sim::DirectVoiceEvent) -> String {
    let name = match event {
        cg_core::sim::DirectVoiceEvent::ArtilleryLaunchReport => "artillery_launch_report",
        cg_core::sim::DirectVoiceEvent::WingmanHandoffAcknowledge => "wingman_handoff_acknowledge",
    };
    format!("{{\"kind\":\"audio_event\",\"site\":\"direct_voice\",\"name\":\"{name}\",\"mission_tick\":{tick}}}\n")
}

/// Serialize one mission-trigger PLAY/TEXT sound (`sound_play` site) for the
/// scenario-comparator event stream. The oracle rows carry debugger registers
/// and never enter the filtered comparison; the row exists so the rust stream
/// is recognized as rust-produced and trigger sounds stay auditable.
fn replay_trigger_sound_line(tick: i64, sound: &crate::mission_session::TriggerSoundRow) -> String {
    match sound {
        crate::mission_session::TriggerSoundRow::Serialized(asset) => format!(
            "{{\"kind\":\"audio_event\",\"site\":\"sound_play\",\"mission_tick\":{tick},\"asset\":{asset:?}}}\n"
        ),
        crate::mission_session::TriggerSoundRow::Numbered(number) => format!(
            "{{\"kind\":\"audio_event\",\"site\":\"sound_play\",\"mission_tick\":{tick},\"sound_number\":{number}}}\n"
        ),
    }
}

/// Serialize one shared master-RNG consumer-ledger row. `site` is the
/// compile-time draw location (`file:line`) - the consumer's identity in
/// the current build; analysis maps these to oracle semantic consumers
/// (wind update, turbulence, constructor sound pitch, yaw noise, ...).
fn replay_rng_draw_line(record: &cg_mission::rng_ledger::RngDrawRecord) -> String {
    // Normalize path separators: Windows compile-time locations use
    // backslashes, which are invalid bare JSON escapes.
    let site_file = record.site_file.replace('\\', "/");
    let oracle_va = if record.oracle_va != 0 {
        format!("\"0x{:08x}\"", record.oracle_va)
    } else {
        "null".to_string()
    };
    format!(
        "{{\"kind\":\"rng_draw\",\"mission_tick\":{},\"ordinal\":{},\"object\":{},\"value\":{},\"value_hex\":\"{:08x}\",\"oracle_va\":{},\"site\":\"{}:{}\"}}\n",
        record.tick, record.ordinal, record.object_index, record.value, record.value, oracle_va, site_file, record.site_line,
    )
}

/// Serialize one replay checkpoint as newline-delimited JSON. The digest is
/// the whole deterministic cg-core state; the player fields are denormalized for
/// direct comparison with oracle memory captures.
fn replay_trace_line(tick: i64, sim: &cg_core::Sim, final_entry: bool) -> String {
    use std::fmt::Write as _;
    // The control column is the merged oracle control-record latch - the
    // persistent per-object bytes driving this tick - not any single input
    // frame. `frame` is the 1-indexed generation number currently merged
    // (0 during the no-input startup ticks); rows align with oracle
    // checkpoints by mission tick, never by frame index.
    let generation = tick / TICKS_PER_GENERATION;
    let mut control = String::with_capacity(16);
    if let Some(record) = sim.oracle_control_record {
        for byte in record.bytes {
            let _ = write!(control, "{byte:02x}");
        }
    }
    let mut line = format!(
        "{{\"kind\":\"state\",\"frame\":{generation},\"tick\":{},\"digest\":\"{:016x}\",\"camera\":0,\"control\":\"{control}\"",
        sim.tick,
        sim.digest(),
    );
    if let Some(player) = sim.player.and_then(|id| sim.objects.get(id)) {
        let _ = write!(
            line,
            ",\"player\":{{\"x\":{},\"z\":{},\"altitude\":{},\"vx\":{},\"vz\":{},\"vy\":{},\"yaw\":{},\"pitch\":{},\"roll\":{},\"rotor\":{},\"rotor_rail\":{},\"rotor_output\":{},\"collective_accum\":{},\"gear_channel\":{},\"lift\":{},\"agl\":{},\"previous_clearance\":{},\"target\":{},\"descent\":{},\"stress\":{},\"yaw_rate\":{},\"airspeed\":{},\"sideslip\":{},\"gear_offset\":{},\"rng\":{},\"hull\":{}}}",
            player.x,
            player.z,
            player.alt,
            player.vx,
            player.vz,
            player.vy,
            player.yaw,
            player.pitch,
            player.roll,
            player.dynamics.rotor_out,
            player.dynamics.rotor_rail,
            player.dynamics.rotor_out,
            player.dynamics.collective_eff,
            player.dynamics.gear_channel,
            player.dynamics.lift_inst,
            player.dynamics.agl,
            player.dynamics.agl_prev,
            player.dynamics.target,
            player.dynamics.descent,
            player.dynamics.stress,
            player.dynamics.yaw_rate,
            player.dynamics.airspeed,
            player.dynamics.sideslip,
            player.dynamics.gear_offset,
            player.dynamics.rng,
            player.hull,
        );
    } else {
        line.push_str(",\"player\":null");
    }
    // Detailed ordnance/neighborhood diagnostics. These fields are additive
    // replay-trace evidence: checkpoints still compare by digest and player
    // lanes, while combat analysis can inspect exact projectile/effect/victim
    // positions without changing simulation behavior.
    let dynamic: Vec<(i64, i64, i64)> = sim
        .objects
        .iter_indexed()
        .filter(|(_, object)| {
            object.alive
                && (object.behavior.is_ordnance() || object.behavior == cg_core::object::Behavior::Effect)
        })
        .map(|(_, object)| (object.x, object.z, object.alt))
        .collect();
    line.push_str(",\"objects\":[");
    let mut first_object = true;
    for (index, object) in sim.objects.iter_indexed() {
        if !object.alive {
            continue;
        }
        let dynamic_object = object.behavior.is_ordnance()
            || object.behavior == cg_core::object::Behavior::Effect
            || object.behavior == cg_core::object::Behavior::Debris;
        let near_dynamic = dynamic.iter().any(|&(x, z, alt)| {
            (object.x as i32).wrapping_sub(x as i32).abs() < DIAGNOSTIC_NEAR_DYNAMIC_HORIZONTAL_RADIUS
                && (object.z as i32).wrapping_sub(z as i32).abs()
                    < DIAGNOSTIC_NEAR_DYNAMIC_HORIZONTAL_RADIUS
                && (object.alt - alt).abs() < DIAGNOSTIC_NEAR_DYNAMIC_ALTITUDE_RADIUS
        });
        if !dynamic_object && !near_dynamic {
            continue;
        }
        if !first_object {
            line.push(',');
        }
        first_object = false;
        let profile = sim.collision_profile_at(index, object);
        let _ = write!(
            line,
            "{{\"i\":{},\"g\":{},\"b\":\"{:?}\",\"unit\":{},\"x\":{},\"z\":{},\"alt\":{},\"vx\":{},\"vz\":{},\"vy\":{},\"age\":{},\"hull\":{},\"flags\":{},\"pitch\":{},\"yaw\":{},\"cr\":{},\"hr\":{},\"lo\":{},\"hi\":{}}}",
            index,
            object.generation,
            object.behavior,
            object.unit.map(|unit| unit.0 as i64).unwrap_or(-1),
            object.x,
            object.z,
            object.alt,
            object.vx,
            object.vz,
            object.vy,
            object.age,
            object.hull,
            object.flags,
            object.pitch,
            object.yaw,
            profile.coarse_radius,
            profile.horizontal_radius,
            profile.lower_extent,
            profile.upper_extent,
        );
    }
    line.push(']');
    // Airframes are first-class deterministic-state evidence even when no ordnance is
    // active.  Oracle object-census traces use these lanes to identify which
    // conditional AI/terrain RNG consumer fires before any physics diverges.
    line.push_str(",\"aircraft\":[");
    let mut first_aircraft = true;
    for (index, object) in sim.objects.iter_indexed() {
        if !object.alive
            || !matches!(
                object.behavior,
                cg_core::object::Behavior::Helicopter | cg_core::object::Behavior::FixedWing
            )
        {
            continue;
        }
        if !first_aircraft {
            line.push(',');
        }
        first_aircraft = false;
        let ai = sim.aircraft_ai_state(cg_core::object::ObjectId {
            index,
            generation: object.generation,
        });
        let controls = ai.map(|state| state.controls.bytes).unwrap_or([0; 8]);
        let _ = write!(
            line,
            "{{\"i\":{},\"g\":{},\"b\":\"{:?}\",\"x\":{},\"z\":{},\"alt\":{},\"vx\":{},\"vz\":{},\"vy\":{},\"yaw\":{},\"pitch\":{},\"roll\":{},\"rr\":{},\"rm\":{},\"gc\":{},\"ro\":{},\"go\":{},\"lift\":{},\"mv\":\"{:?}\",\"route\":{},\"ctrl\":{},\"c0\":{},\"c1\":{},\"c2\":{},\"c3\":{},\"c4\":{},\"c6\":{},\"c7\":{},\"target\":{}}}",
            index,
            object.generation,
            object.behavior,
            object.x,
            object.z,
            object.alt,
            object.vx,
            object.vz,
            object.vy,
            object.yaw,
            object.pitch,
            object.roll,
            object.dynamics.rotor_rail,
            if object.dynamics.rotor_moving { 1 } else { 0 },
            if object.dynamics.ground_contact_prev { 1 } else { 0 },
            object.dynamics.rotor_out,
            object.dynamics.gear_offset,
            object.dynamics.lift_inst,
            ai.map(|state| state.move_verb),
            ai.map(|state| state.route).unwrap_or(0),
            ai.map(|state| state.control).unwrap_or(0),
            controls[0],
            controls[1],
            controls[2],
            controls[3],
            controls[4],
            controls[6],
            controls[7],
            ai.and_then(|state| state.target).map(|target| target.index as i64).unwrap_or(-1),
        );
    }
    line.push(']');
    let _ = write!(
        line,
        ",\"stores_channel\":{},\"mission_state\":{},\"selected_weapon\":{},\"wind_x\":{},\"wind_z\":{},\"wind_direction\":{},\"wind_strength\":{},\"wind_jitter\":{},\"wind_rng\":{},\"final\":{}}}\n",
        sim.stores_rail,
        sim.mission_state,
        sim.selected_weapon.index(),
        sim.wind.vector_x,
        sim.wind.vector_z,
        sim.wind.direction,
        sim.wind.strength,
        sim.wind.jitter,
        sim.wind.rng,
        if final_entry { "true" } else { "false" },
    );
    line
}

fn push_json_i64_array(line: &mut String, name: &str, values: &[i64]) {
    use std::fmt::Write as FmtWrite;
    let _ = write!(line, ",\"{}\":[", name);
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            line.push(',');
        }
        let _ = write!(line, "{}", value);
    }
    line.push(']');
}

fn semantic_behavior_code(behavior: cg_core::object::Behavior) -> i64 {
    match behavior {
        cg_core::object::Behavior::Helicopter => 1,
        cg_core::object::Behavior::FixedWing => 2,
        cg_core::object::Behavior::Vehicle => 3,
        cg_core::object::Behavior::Structure => 4,
        cg_core::object::Behavior::Windsock => 5,
        cg_core::object::Behavior::Projectile => 6,
        cg_core::object::Behavior::Bullet => 7,
        cg_core::object::Behavior::Hellfire => 8,
        cg_core::object::Behavior::Stinger => 9,
        cg_core::object::Behavior::Debris => 10,
        cg_core::object::Behavior::Effect => 11,
    }
}

/// Serialize the oracle-addressable semantic state after one completed tick.
/// Object rows are keyed by the oracle-visible raw slot index. Vacant-never
/// allocated Rust slots export zero; retired objects export their retained
/// residue exactly as the arena still holds it. This is observability output
/// only and is not read back into simulation state.
fn semantic_trace_line(tick: i64, sim: &cg_core::Sim) -> String {
    use std::fmt::Write as FmtWrite;
    let slots = sim.objects.len();
    let mut behavior = Vec::with_capacity(slots);
    let mut active_flags = Vec::with_capacity(slots);
    let mut x = Vec::with_capacity(slots);
    let mut z = Vec::with_capacity(slots);
    let mut altitude = Vec::with_capacity(slots);
    let mut hit_points = Vec::with_capacity(slots);
    let mut vx = Vec::with_capacity(slots);
    let mut vz = Vec::with_capacity(slots);
    let mut vy = Vec::with_capacity(slots);
    let mut pitch = Vec::with_capacity(slots);
    let mut yaw = Vec::with_capacity(slots);
    let mut roll = Vec::with_capacity(slots);
    let mut route_waypoint = Vec::with_capacity(slots);
    let mut control_state = Vec::with_capacity(slots);
    let mut target_link = Vec::with_capacity(slots);
    let mut previous_target_link = Vec::with_capacity(slots);
    let mut rotor_rail = Vec::with_capacity(slots);
    let mut descent = Vec::with_capacity(slots);
    let mut yaw_rate = Vec::with_capacity(slots);
    let mut gear_channel = Vec::with_capacity(slots);
    let mut lift = Vec::with_capacity(slots);
    let mut control_bytes: [Vec<i64>; 8] = std::array::from_fn(|_| Vec::with_capacity(slots));

    for index in 0..slots {
        let slot = index as u32;
        let probe_id = cg_core::ObjectId {
            index: slot,
            generation: 0,
        };
        let (route, control_lane) = sim.objects.route_control(probe_id).unwrap_or((0, 0));
        route_waypoint.push(i64::from(route));
        control_state.push(i64::from(control_lane));
        if let Some(object) = sim.objects.get_index(slot) {
            let id = cg_core::ObjectId {
                index: slot,
                generation: object.generation,
            };
            let ai = sim.aircraft_ai_state(id);
            let ground_ai = sim.ground_ai_state(id);
            let is_player = sim.player.map(|player| player.index) == Some(slot);
            let packed_control = if is_player {
                sim.oracle_control_record
            } else {
                ai.map(|state| state.controls)
            };
            let target = if is_player {
                sim.current_target
            } else {
                ai.and_then(|state| state.target)
                    .or_else(|| ground_ai.and_then(|state| state.target))
            };
            let previous_target = if is_player {
                sim.previous_target
            } else {
                ai.and_then(|state| state.previous_target)
                    .or_else(|| ground_ai.and_then(|state| state.previous_target))
            };
            behavior.push(semantic_behavior_code(object.behavior));
            active_flags.push(i64::from(object.flags & cg_core::object_flags::FLAGS_BYTE));
            x.push(i64::from(object.x as i32));
            z.push(i64::from(object.z as i32));
            altitude.push(i64::from(object.alt as i32));
            hit_points.push(object.hull as i32 as i64);
            vx.push(i64::from(object.vx as i32));
            vz.push(i64::from(object.vz as i32));
            vy.push(i64::from(object.vy as i32));
            pitch.push(i64::from(object.pitch));
            yaw.push(i64::from(object.yaw));
            roll.push(i64::from(object.roll));
            // Oracle DAT_0048ad80 semantics: the allocator writes -1, but
            // the guided-missile constructor (004a846d) then copies the
            // LAUNCHER's own-target lane - the lock inherited at spawn,
            // which Rust carries as MissileState.own_target and clears to
            // -1 on guidance lock loss exactly like the oracle's lane.
            // Kill-self never writes the lane, so a retired missile keeps
            // exporting its last own-target until the slot is reclaimed
            // (generation-guarded `retired_target_link`). CHUNK debris
            // inherits the wreck's slot index into this same lane via
            // `004386d1` - carried by the ordnance owner table.
            // Bullets, rockets, and effects keep the allocator's -1.
            let missile_link = sim
                .missile_state(slot)
                .map(|state| state.own_target)
                .or_else(|| sim.retired_target_link(slot, object.generation))
                .or_else(|| {
                    (object.behavior == cg_core::object::Behavior::Debris)
                        .then(|| sim.ordnance_owner_link(id).map(i64::from))
                        .flatten()
                });
            target_link.push(
                target
                    .map(|target| target.index as i64)
                    .or(missile_link)
                    .unwrap_or(-1),
            );
            // Oracle DAT_0048cd80 semantics: the allocator (004a7e37) writes
            // only DAT_0048ad80 = -1 on spawn; the previous-target lane is
            // pure slot residue - -1 for mission objects (their constructor
            // fills it) but 0 for dynamic ordnance in first-generation
            // slots, which ordnance bodies never touch (c1m4 capture: the
            // spawned bullet carries 0 while the player lanes hold -1).
            // Objects without an AI-state block therefore export residue,
            // not the no-target sentinel.
            previous_target_link.push(match previous_target {
                Some(target) => target.index as i64,
                None if object.unit.is_none() && ai.is_none() && !is_player => 0,
                None => -1,
            });
            // Oracle lane DAT_0048ed80 is shared: TRCK/TRAC chassis own it
            // as their desired-speed rail while flight rewrites it as the
            // rotor rail - export whichever side owns the lane.
            rotor_rail.push(i64::from(sim.object_rail_lane(id)));
            // Oracle lane DAT_00486d80 is shared: PUFF/CPUF verbs own it as
            // their emission cadence counter while flight rewrites it as
            // descent - export whichever side owns the lane for this object.
            descent.push(i64::from(sim.object_descent_lane(id)));
            // Oracle lanes DAT_00488d80/00492d80/00494d80 are also shared:
            // the ground chassis bodies own them as yaw control, steering
            // target, and speed servo respectively; flight objects show
            // the dynamics channels.
            yaw_rate.push(i64::from(sim.object_yaw_rate_lane(id)));
            gear_channel.push(i64::from(sim.object_gear_lane(id)));
            lift.push(i64::from(sim.object_lift_lane(id)));
            if let Some(control) = packed_control {
                for (byte_index, byte) in control.bytes.iter().enumerate() {
                    control_bytes[byte_index].push(i64::from(*byte));
                }
            } else {
                for byte_lane in &mut control_bytes {
                    byte_lane.push(0);
                }
            }
        } else {
            // Oracle residue semantics for the target-link lanes: the
            // allocation scanner writes -1 on spawn and live scans keep it
            // current, so a never-allocated slot (generation 0, vacant)
            // still shows its zeroed residue while a previously allocated
            // vacant slot keeps the last written value (-1 for the common
            // targetless retirement).
            let link_residue = if sim.objects.slot_generation(slot) == 0 {
                0
            } else {
                -1
            };
            behavior.push(0);
            active_flags.push(0);
            x.push(0);
            z.push(0);
            altitude.push(0);
            hit_points.push(0);
            vx.push(0);
            vz.push(0);
            vy.push(0);
            pitch.push(0);
            yaw.push(0);
            roll.push(0);
            target_link.push(link_residue);
            previous_target_link.push(link_residue);
            rotor_rail.push(0);
            descent.push(0);
            yaw_rate.push(0);
            gear_channel.push(0);
            lift.push(0);
            for byte_lane in &mut control_bytes {
                byte_lane.push(0);
            }
        }
    }

    let generation = if tick <= 0 {
        0
    } else {
        tick / TICKS_PER_GENERATION
    };
    let mut line = format!(
        "{{\"kind\":\"semantic_tick\",\"schema\":\"comanche-gold-rust-semantic-state-v1\",\"tick\":{},\"input_generation\":{},\"objects\":{{",
        tick, generation,
    );
    line.push_str("\"behavior\":[");
    for (index, value) in behavior.iter().enumerate() {
        if index != 0 {
            line.push(',');
        }
        let _ = write!(line, "{}", value);
    }
    line.push(']');
    for (name, values) in [
        ("active_flags", active_flags),
        ("x", x),
        ("z", z),
        ("altitude", altitude),
        ("hit_points", hit_points),
        ("vx", vx),
        ("vz", vz),
        ("vy", vy),
        ("pitch", pitch),
        ("yaw", yaw),
        ("roll", roll),
        ("route_waypoint", route_waypoint),
        ("control_state", control_state),
        ("target_link", target_link),
        ("previous_target_link", previous_target_link),
        ("rotor_rail", rotor_rail),
        ("descent", descent),
        ("yaw_rate", yaw_rate),
        ("gear_channel", gear_channel),
        ("lift", lift),
    ] {
        push_json_i64_array(&mut line, name, &values);
    }
    for (byte_index, values) in control_bytes.iter().enumerate() {
        push_json_i64_array(&mut line, &format!("control{}", byte_index), values);
    }
    line.push_str("},\"globals\":{");
    let _ = write!(
        line,
        "\"shared_rng\":{},\"wind_x\":{},\"wind_z\":{},\"wind_direction\":{},\"wind_strength\":{},\"wind_jitter\":{},\"mission_state\":{}",
        sim.wind.rng,
        sim.wind.vector_x,
        sim.wind.vector_z,
        sim.wind.direction,
        sim.wind.strength,
        sim.wind.jitter,
        sim.mission_state,
    );
    if let Some(triggers) = sim.triggers.as_ref() {
        let edge = triggers.edge_fired_bytes();
        let flash = triggers.flash_busy_until();
        let (voice_busy_until, voice_host_active) = triggers.voice_state();
        let _ = write!(
            line,
            ",\"trigger_pend_arming_timer\":{},\"trigger_target_slot_cache\":{},\"trigger_terminal_latch\":{},\"trigger_voice_busy_until\":{},\"trigger_voice_host_active\":{}",
            triggers.pend_channel_deadline(),
            triggers.target_slot_cache(),
            triggers.terminal_latch_code(),
            voice_busy_until,
            if voice_host_active { 1 } else { 0 },
        );
        push_json_i64_array(
            &mut line,
            "trigger_edge_fired",
            &edge
                .iter()
                .map(|value| i64::from(*value))
                .collect::<Vec<_>>(),
        );
        push_json_i64_array(
            &mut line,
            "trigger_flash_busy_until",
            &flash.iter().copied().collect::<Vec<_>>(),
        );
    }
    line.push_str("}}\n");
    line
}

/// Minimal SHA-256 implementation for canonical frame-capture metadata.  The
/// comanche binary deliberately keeps its dependency surface small; capture
/// payloads are only a few hundred KiB, so the simple padded-buffer form is
/// sufficient.
fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(128);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (index, word) in w.iter_mut().take(16).enumerate() {
            let byte_offset = index * 4;
            *word = u32::from_be_bytes([
                chunk[byte_offset],
                chunk[byte_offset + 1],
                chunk[byte_offset + 2],
                chunk[byte_offset + 3],
            ]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for word in h {
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// Advance the shell-side camera pose without consuming input or stepping the
/// simulation.  Replay steps `Sim` directly from packed oracle controls, but
/// rendering is a pure function of the post-step state plus this camera pose.
fn update_replay_camera_pose(session: &mut MissionSession) {
    let mut view = camera::CameraPose::direct(&camera::ObjectSnapshot {
        x: session.cam.x,
        z: session.cam.z,
        alt: session.cam.alt,
        vx: 0,
        vz: 0,
        vy: 0,
        yaw: session.cam.angle,
        pitch: 0,
        roll: 0,
        vertical_offset: 0,
        radius: 0,
        table_index: u32::MAX,
    });
    if let Some(player) = session
        .sim
        .player
        .and_then(|id| session.sim.objects.get(id))
    {
        let player_snapshot = camera::ObjectSnapshot::from(player);
        let target_snapshot = session
            .sim
            .current_target
            .and_then(|id| session.sim.objects.get(id))
            .map(camera::ObjectSnapshot::from);
        let missile = newest_ordnance_candidate(&session.sim);
        let terrain = session.terrain.clone();
        session.camera_system.update_tracking(&player_snapshot);
        view = session.camera_system.compute_pose(
            &player_snapshot,
            target_snapshot.as_ref(),
            missile,
            move |x, z| terrain.direct_height_world(x, z),
        );
        session.cam.x = view.x;
        session.cam.z = view.z;
        session.cam.alt = view.alt;
        session.cam.angle = view.yaw;
        session.player_world = (view.x, view.alt, view.z);
        // Keep the terrain reference at zero pitch; replay rendering passes
        // the pose angle to the independent terrain/object pitch chains.
        session.cam.horizon = session.base_horizon;
    }
    session.view = view;
}

/// Write one canonical indexed-frame capture in the same file family as the
/// oracle framebuffer probe: raw indexed pixels, raw little-endian depth
/// bytes, a 768-byte RGB palette blob, and JSON metadata.
fn write_replay_frame_dump(
    dir: &Path,
    mission: &str,
    recording_frame: usize,
    session: &MissionSession,
    palette: &[[u8; 3]; 256],
    indexed: &[u8],
) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("create frame dump dir {}: {error}", dir.display()))?;
    let stem = format!(
        "{}_frame_{recording_frame:06}",
        mission.to_ascii_lowercase()
    );
    let fb_path = dir.join(format!("{stem}.fb.bin"));
    let depth_path = dir.join(format!("{stem}.depth.bin"));
    let palette_path = dir.join(format!("{stem}.palette.bin"));
    let meta_path = dir.join(format!("{stem}.json"));
    std::fs::write(&fb_path, indexed).map_err(|error| format!("write {}: {error}", fb_path.display()))?;
    let mut depth = Vec::with_capacity(session.frame.depth.len() * 2 + 16);
    for &value in &session.frame.depth {
        depth.extend_from_slice(&cg_harness::legacy_capture_depth_value(value).to_le_bytes());
    }
    depth.resize(session.frame.depth.len() * 2 + 16, 0);
    std::fs::write(&depth_path, &depth)
        .map_err(|error| format!("write {}: {error}", depth_path.display()))?;
    let mut palette_bytes = Vec::with_capacity(768);
    for rgb in palette {
        palette_bytes.extend_from_slice(rgb);
    }
    std::fs::write(&palette_path, &palette_bytes)
        .map_err(|error| format!("write {}: {error}", palette_path.display()))?;

    let player = session
        .sim
        .player
        .and_then(|id| session.sim.objects.get(id));
    let player_json = if let Some(player) = player {
        format!(
            "{{\"x\":{},\"z\":{},\"altitude\":{},\"vx\":{},\"vz\":{},\"vy\":{},\"yaw\":{},\"pitch\":{},\"roll\":{}}}",
            player.x as i32,
            player.z as i32,
            player.alt as i32,
            player.vx as i32,
            player.vz as i32,
            player.vy as i32,
            player.yaw as i32,
            player.pitch as i32,
            player.roll as i32,
        )
    } else {
        "null".to_string()
    };
    let camera_json = format!(
        "{{\"x\":{},\"z\":{},\"altitude\":{},\"yaw\":{},\"pitch\":{},\"roll\":{}}}",
        session.view.x as i32,
        session.view.z as i32,
        session.view.alt as i32,
        session.view.yaw as i32,
        session.view.pitch,
        session.view.roll,
    );
    let fb_size = indexed.len();
    let depth_size = depth.len();
    let metadata = format!(
        concat!(
            "{{\n",
            "  \"format\": \"comanche-gold-framebuffer-capture-v1\",\n",
            "  \"source\": \"rust\",\n",
            "  \"mission\": \"{mission}\",\n",
            "  \"recording_frame\": {recording_frame},\n",
            "  \"mission_tick\": {mission_tick},\n",
            "  \"capture_point\": null,\n",
            "  \"geometry\": {{\n",
            "    \"pitch\": {pitch},\n",
            "    \"width\": {width},\n",
            "    \"height\": {height},\n",
            "    \"framebuffer_size\": {fb_size},\n",
            "    \"depth_size\": {depth_size},\n",
            "    \"bpp_factor\": 1\n",
            "  }},\n",
            "  \"player\": {player_json},\n",
            "  \"camera\": {camera_json},\n",
            "  \"pacer\": {{\"mode\": \"native-replay-one-input-frame-per-twelve-sim-steps\"}},\n",
            "  \"files\": {{\n",
            "    \"framebuffer\": \"{fb_file}\",\n",
            "    \"depth\": \"{depth_file}\",\n",
            "    \"palette\": \"{palette_file}\"\n",
            "  }},\n",
            "  \"hashes\": {{\n",
            "    \"framebuffer_sha256\": \"{fb_hash}\",\n",
            "    \"depth_sha256\": \"{depth_hash}\",\n",
            "    \"palette_sha256\": \"{palette_hash}\"\n",
            "  }}\n",
            "}}\n"
        ),
        mission = mission,
        recording_frame = recording_frame,
        mission_tick = session.sim.tick,
        pitch = session.frame.width,
        width = session.frame.width,
        height = session.frame.height,
        fb_size = fb_size,
        depth_size = depth_size,
        player_json = player_json,
        camera_json = camera_json,
        fb_file = fb_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default(),
        depth_file = depth_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default(),
        palette_file = palette_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default(),
        fb_hash = sha256_hex(indexed),
        depth_hash = sha256_hex(&depth),
        palette_hash = sha256_hex(&palette_bytes),
    );
    std::fs::write(&meta_path, metadata)
        .map_err(|error| format!("write {}: {error}", meta_path.display()))?;
    println!(
        "frame dump {recording_frame}: tick={} {}x{} fb_sha256={}",
        session.sim.tick,
        session.frame.width,
        session.frame.height,
        &sha256_hex(indexed)[..16],
    );
    Ok(())
}

/// Map one world-space axis to the terrain cell index printed by the replay
/// spawn diagnostic probes. This is observability mapping, not simulation
/// terrain sampling behavior.
fn diagnostic_terrain_probe_cell_mapping(coordinate: i32, terrain_size: i32) -> i32 {
    ((coordinate.wrapping_add(1 << 18)) >> 19).rem_euclid(terrain_size)
}

fn print_elevation_rot90_and_cell_probes(image: &cg_asset::lzp1::Lzp1Image) {
    let column = 704usize;
    let row = 419usize;
    let width = image.width;
    let height = image.height;
    let pixel_at = |x: usize, y: usize| image.pixels[y * width + x];
    let center_x = row;
    let center_y = width - 1 - column;
    let mut rot90_neighborhood = Vec::new();
    for dy in -2i32..=2 {
        for dx in -2i32..=2 {
            rot90_neighborhood.push((
                dx,
                dy,
                pixel_at(
                    (center_x as i32 + dx).rem_euclid(width as i32) as usize,
                    (center_y as i32 + dy).rem_euclid(height as i32) as usize,
                ),
            ));
        }
    }
    println!(
        "replay elevation rot90 neighborhood: {:?}",
        rot90_neighborhood
    );
    let mut rot90_offsets24 = Vec::new();
    for dy in -64i32..=64 {
        for dx in -64i32..=64 {
            let value = pixel_at(
                (center_x as i32 + dx).rem_euclid(width as i32) as usize,
                (center_y as i32 + dy).rem_euclid(height as i32) as usize,
            );
            if value == 24 {
                rot90_offsets24.push((dx, dy));
            }
        }
    }
    println!(
        "replay elevation rot90 value24 offsets within64: {:?}",
        rot90_offsets24
    );
    for (cell_col, cell_row) in [
        (100usize, 100usize),
        (200, 700),
        (704, 419),
        (500, 500),
        (10, 10),
        (900, 900),
    ] {
        let values = [
            pixel_at(cell_col, cell_row),
            pixel_at(cell_row, width - 1 - cell_col),
            pixel_at(width - 1 - cell_col, height - 1 - cell_row),
            pixel_at(height - 1 - cell_row, cell_col),
            pixel_at(cell_row, cell_col),
            pixel_at(width - 1 - cell_col, cell_row),
            pixel_at(height - 1 - cell_row, width - 1 - cell_col),
            pixel_at(cell_col, height - 1 - cell_row),
        ];
        println!("replay elevation cell ({cell_col},{cell_row}) transforms={values:?}");
    }
}

fn print_elevation_transform_probe(assets: &mut dyn AssetSource, elevation_map: &str) {
    let Ok(Some(raw)) = assets.extract(elevation_map.trim()) else {
        return;
    };
    let Ok(image) = cg_asset::lzp1::decode(&raw) else {
        return;
    };
    let column = 704usize;
    let row = 419usize;
    let width = image.width;
    let height = image.height;
    let pixel_at = |x: usize, y: usize| image.pixels[y * width + x];
    println!(
        "replay elevation probe: file={} normal={} transpose={} vflip={} hflip={} rot180={}",
        elevation_map.trim(),
        pixel_at(column, row),
        pixel_at(row, column),
        pixel_at(column, height - 1 - row),
        pixel_at(width - 1 - column, row),
        pixel_at(width - 1 - column, height - 1 - row),
    );
    let mut nearby24 = Vec::new();
    let mut neighborhood = Vec::new();
    for dy in -8i32..=8 {
        for dx in -8i32..=8 {
            let x = (column as i32 + dx).rem_euclid(width as i32) as usize;
            let y = (row as i32 + dy).rem_euclid(height as i32) as usize;
            let value = pixel_at(x, y);
            if value == 24 {
                nearby24.push((dx, dy));
            }
            if dy.abs() <= 1 && dx.abs() <= 1 {
                neighborhood.push(value);
            }
        }
    }
    println!(
        "replay elevation neighborhood: center3x3={:?} value24_offsets={:?}",
        neighborhood, nearby24,
    );
    let transforms = [
        ("id", pixel_at(column, row)),
        ("rot90", pixel_at(row, width - 1 - column)),
        ("rot180", pixel_at(width - 1 - column, height - 1 - row)),
        ("rot270", pixel_at(height - 1 - row, column)),
        ("transpose", pixel_at(row, column)),
        ("transpose_rot90", pixel_at(width - 1 - column, row)),
        ("transpose_rot180", pixel_at(height - 1 - row, width - 1 - column)),
        ("transpose_rot270", pixel_at(column, height - 1 - row)),
    ];
    println!("replay elevation transforms: {:?}", transforms);
    print_elevation_rot90_and_cell_probes(&image);
}

/// Run a native `.REC` stream or preserved capture artifact through the real
/// mission spawn path with direct packed-control injection. This command is
/// intentionally headless and deterministic: no wall-clock audio, camera,
/// presentation timing, keyboard input, or frame rendering participates in
/// simulation state.
pub(crate) fn run_replay(options: &ReplayOptions) -> Result<(), String> {
    let artifact = rec_artifact::read_recording_artifact(Path::new(&options.recording))?;
    let rec = cg_core::OracleRec::parse(&artifact.data).map_err(|error| error.to_string())?;
    let stem = rec.mission_stem();
    println!(
        "replay loaded: mission={stem} frames={} bytes={}",
        rec.frames.len(),
        artifact.data.len(),
    );
    if options.input_transitions {
        use std::fmt::Write as _;
        let mut previous: Option<([u8; 8], u8)> = None;
        let mut transitions = 0usize;
        for (frame_index, frame) in rec.frames.iter().enumerate() {
            let current = (frame.control.bytes, frame.camera);
            if previous == Some(current) {
                continue;
            }
            let mut control = String::with_capacity(16);
            for byte in frame.control.bytes {
                let _ = write!(control, "{byte:02x}");
            }
            println!(
                "input frame {frame_index:4}: control={control} camera={:02x}",
                frame.camera
            );
            previous = Some(current);
            transitions += 1;
        }
        println!("input transitions: {transitions}");
    }
    let mut assets = build_vfs(&options.pff);
    if let Some(mission) = load_mission(&mut assets, &stem) {
        println!(
            "replay mission header: lowest_elevation={} cloud_layer_feet={} terrain_scale_bits={}",
            mission.header.lowest_elevation,
            mission.header.cloud_layer_feet,
            mission.header.terrain_scale_bits,
        );
        print_elevation_transform_probe(&mut assets, &mission.header.elevation_map);
    }
    // Shared-RNG consumer ledger: enable before mission construction so
    // spawn-time constructor draws (stamped tick 0) are captured alongside
    // the per-tick consumers. Recording never perturbs the stream - it
    // observes the same values the consumers receive.
    if options.rng_ledger {
        cg_mission::rng_ledger::rng_ledger_enable(true);
        cg_mission::rng_ledger::rng_ledger_clear();
    }
    // Replay is an oracle-comparison surface: gameplay tuning resolves from
    // `--gameplay-tuning` (stock when absent) rather than `comanche.cfg`, so
    // the HP/ammo construction scaling below is installed before object
    // spawn exactly as mission setup would install a config profile.
    let (mut session, replay_palette) = if options.frame_dump.is_some() {
        build_mission_session_with_tuning(
            &mut assets,
            &stem,
            options.frame_dump_size.0,
            options.frame_dump_size.1,
            None,
            options.gameplay_tuning.unwrap_or_default(),
            options.enhanced_hellfires,
        )
    } else {
        build_mission_session_with_tuning(
            &mut assets,
            &stem,
            320,
            200,
            None,
            options.gameplay_tuning.unwrap_or_default(),
            options.enhanced_hellfires,
        )
    };
    // Replay is an oracle-comparison surface: it runs stock rocket/cannon/
    // Hellfire behavior regardless of the local comanche.cfg `[enhancements]`
    // settings. The `--enhanced-rockets` and `--advanced-cannon` flags are
    // the explicit opt-ins for those live behavior channels;
    // `--enhanced-hellfires` was already passed into construction as setup
    // configuration for the normal Hellfire launch path.
    session.sim.enhanced_rockets = options.enhanced_rockets;
    session.sim.enhanced_cannon = options.enhanced_cannon;
    // Same oracle-comparison rule for the render presets: replay always
    // renders stock unless `--enhanced-render[=LEVEL]` (both channels) or a
    // per-channel `--terrain-render`/`--object-render` explicitly opts in.
    session.terrain_distance_level = options.enhanced_terrain.unwrap_or(options.enhanced_render);
    session.object_distance_level = options.enhanced_objects.unwrap_or(options.enhanced_render);
    // The FPS readout is a diagnostic overlay, not scene state: replay
    // frames stay clean unless the flag was explicitly passed.
    session.show_fps = crate::cli_config::cli_show_fps();
    if let Some(seed) = options.wind_rng_seed {
        session.sim.wind.rng = seed;
    }
    if let Some(seed) = options.wind_jitter_seed {
        session.sim.wind.jitter = seed;
    }
    if session.sim.player.is_none() {
        return Err(format!("mission {stem} produced no player object"));
    }
    if let Some(player) = session
        .sim
        .player
        .and_then(|id| session.sim.objects.get(id))
    {
        let x = player.x as i32;
        let z = player.z as i32;
        let cell_col = diagnostic_terrain_probe_cell_mapping(x, session.terrain.size as i32);
        let cell_row = diagnostic_terrain_probe_cell_mapping(z, session.terrain.size as i32);
        let cell = session.terrain.sample_cell(cell_col, cell_row, 0);
        println!(
            "replay spawn probe: x={} z={} col={} row={} scale={} cell={:#010x} direct={} bilinear={} alt={} pitch={} roll={}",
            player.x,
            player.z,
            cell_col,
            cell_row,
            session.terrain.scale_bits(),
            cell.raw(),
            session.terrain.direct_height_world(x, z),
            session.terrain.height_world(x, z),
            player.alt,
            player.pitch,
            player.roll,
        );
    }
    for (index, object) in session.sim.objects.iter_indexed() {
        if !object.alive
            || !matches!(
                object.behavior,
                cg_core::object::Behavior::Helicopter | cg_core::object::Behavior::FixedWing
            )
        {
            continue;
        }
        let x = object.x as i32;
        let z = object.z as i32;
        let cell_col = diagnostic_terrain_probe_cell_mapping(x, session.terrain.size as i32);
        let cell_row = diagnostic_terrain_probe_cell_mapping(z, session.terrain.size as i32);
        let cell = session.terrain.sample_cell(cell_col, cell_row, 0);
        let next_cell = session.terrain.sample_cell(cell_col + 1, cell_row, 0);
        println!(
            "replay aircraft spawn probe: i={} x={} z={} col={} row={} cell={:#010x} next_cell={:#010x} direct={} alt={} gear={} gear_offset={}",
            index,
            object.x,
            object.z,
            cell_col,
            cell_row,
            cell.raw(),
            next_cell.raw(),
            session.terrain.direct_height_world(x, z),
            object.alt,
            object.dynamics.gear_channel,
            object.dynamics.gear_offset,
        );
    }
    let initial_digest = session.sim.digest();
    let total_frames = options
        .max_frames
        .unwrap_or(rec.frames.len())
        .min(rec.frames.len());
    let mut trace_lines = Vec::new();
    let mut event_lines = Vec::new();
    let mut unsupported_commands = [0u32; 256];
    const FIRST_GENERATION_END_TICK: i64 = 2 * TICKS_PER_GENERATION;
    let total_ticks = if options.per_tick_input {
        total_frames as i64
    } else {
        TICKS_PER_GENERATION * (total_frames as i64 + 1)
    };
    let frame_dump_size = (session.frame.width, session.frame.height);
    let mut frame_dump_indexed = options
        .frame_dump
        .as_ref()
        .map(|_| vec![0u8; frame_dump_size.0 * frame_dump_size.1]);
    let mut semantic_writer: Option<Box<dyn Write>> = match options.semantic_trace.as_deref() {
        Some("-") => Some(Box::new(std::io::stdout())),
        Some(path) => Some(Box::new(std::io::BufWriter::new(
            std::fs::File::create(path)
                .map_err(|error| format!("create semantic trace {path}: {error}"))?,
        ))),
        None => None,
    };
    // Construction-time constructor draws are tick-0 consumers in the
    // ledger; drain them into the event rows before the first sim tick.
    if options.rng_ledger {
        for record in cg_mission::rng_ledger::rng_ledger_drain() {
            event_lines.push(replay_rng_draw_line(&record));
        }
    }
    // Mission/POS construction happens before the first replay tick; the
    // oracle profiler only instruments in-mission constructor/kill-self
    // sites, so setup-time lifecycle edges are discarded here exactly like
    // the pre-tick object snapshot the diff emitter used to establish.
    let _ = session.sim.objects.take_lifecycle_events();
    // The PLYR secondary hook (00437d6a) seeds the controlled object's
    // control byte 6 with the rotor-enable bit at construction; install
    // that lane state before the first merge so the record shows the same
    // constructor state the oracle holds at RECL activation.
    session.sim.install_oracle_control_latch_seed();
    // Generation zero's camera byte is part of the startup consumption; the
    // control bytes stay the PLYR-hook seed until the tick-24 distributor
    // boundary.
    if options.frame_dump.is_some() && total_frames != 0 {
        session.camera_system.select_mode(rec.frames[0].camera);
    }
    if let Some(writer) = semantic_writer.as_mut() {
        writer
            .write_all(semantic_trace_line(0, &session.sim).as_bytes())
            .map_err(|error| format!("write semantic trace tick 0: {error}"))?;
    }
    for tick in 1..=total_ticks {
        let (merge_generation, consumed_generation) = if options.per_tick_input {
            (
                usize::try_from(tick - 1)
                    .ok()
                    .filter(|generation| *generation < total_frames),
                None,
            )
        } else {
            let merge = if tick >= FIRST_GENERATION_END_TICK && tick % TICKS_PER_GENERATION == 0 {
                let generation = (tick / TICKS_PER_GENERATION - 2) as usize;
                (generation < total_frames).then_some(generation)
            } else {
                None
            };
            let consumed = if tick >= FIRST_GENERATION_END_TICK && tick % TICKS_PER_GENERATION == 0
            {
                let generation = (tick / TICKS_PER_GENERATION - 1) as usize;
                (generation < total_frames).then_some(generation)
            } else {
                None
            };
            (merge, consumed)
        };
        if let Some(generation) = merge_generation {
            let frame = &rec.frames[generation];
            if let Some(command) = session.sim.merge_oracle_control_frame(&frame.control) {
                if command.tag != cg_core::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET {
                    unsupported_commands[usize::from(command.tag)] += 1;
                }
            }
        }
        let camera_generation = if options.per_tick_input {
            merge_generation
        } else {
            consumed_generation
        };
        if let Some(generation) = camera_generation {
            if options.frame_dump.is_some() {
                session
                    .camera_system
                    .select_mode(rec.frames[generation].camera);
            }
        }
        session.step_simulation(&cg_core::SimInputs::default());
        // Generation-boundary dumping uses the native replay phase: generation
        // zero completes at tick 24 and generation G >= 1 completes at tick
        // 12*(G+1). Oracle framebuffer captures are producer-boundary plus
        // next-render artifacts and do not always land on that ideal phase, so
        // explicit FRAME=TICK overrides win whenever present.
        let explicit_dump_generation = options
            .frame_dump_ticks
            .iter()
            .find(|(_, target_tick)| *target_tick == tick)
            .map(|(frame, _)| *frame);
        let dump_generation = explicit_dump_generation.or_else(|| {
            if tick < FIRST_GENERATION_END_TICK || tick % TICKS_PER_GENERATION != 0 {
                return None;
            }
            let generation = (tick / TICKS_PER_GENERATION - 1) as usize;
            let has_explicit_tick = options
                .frame_dump_ticks
                .iter()
                .any(|(frame, _)| *frame == generation);
            let selected = generation != 0
                && !has_explicit_tick
                && if options.frame_dump_frames.is_empty() {
                    options.frame_dump_ticks.is_empty()
                        && (generation % options.digest_interval == 0 || generation == total_frames)
                } else {
                    options.frame_dump_frames.contains(&generation)
                };
            selected.then_some(generation)
        });
        let rng_bump_frame = if options.per_tick_input {
            tick as usize
        } else {
            (tick / TICKS_PER_GENERATION) as usize
        };
        let rng_bumps = options
            .rng_bump_frames
            .iter()
            .filter(|frame| **frame == rng_bump_frame)
            .count();
        for _ in 0..rng_bumps {
            session.sim.wind.advance_rng();
        }
        let (positional_sounds, direct_voices, trigger_sounds) =
            session.handle_effects_deterministic();
        for event in &positional_sounds {
            event_lines.push(replay_positional_sound_line(tick, event));
        }
        for event in &direct_voices {
            event_lines.push(replay_direct_voice_line(tick, event));
        }
        for sound in &trigger_sounds {
            // Trigger sounds latch inside this step's trigger evaluation,
            // which sees the post-increment mission tick - the same value
            // the post-step loop tick reports.
            event_lines.push(replay_trigger_sound_line(tick, sound));
        }
        if options.rng_ledger {
            for record in cg_mission::rng_ledger::rng_ledger_drain() {
                event_lines.push(replay_rng_draw_line(&record));
            }
        }
        for event in session.sim.objects.take_lifecycle_events() {
            event_lines.push(replay_lifecycle_event_line(tick, &event));
        }
        if let Some(writer) = semantic_writer.as_mut() {
            writer
                .write_all(semantic_trace_line(tick, &session.sim).as_bytes())
                .map_err(|error| format!("write semantic trace tick {tick}: {error}"))?;
        }
        if let (Some(dir), Some(indexed)) =
            (options.frame_dump.as_ref(), frame_dump_indexed.as_mut())
        {
            // Camera smoothing/tracking is shell state and advances on the
            // simulation quantum even though rendering itself is pure.
            update_replay_camera_pose(&mut session);
            if let Some(generation) = dump_generation {
                session.render(indexed);
                write_replay_frame_dump(
                    Path::new(dir),
                    &stem,
                    generation,
                    &session,
                    replay_palette.as_ref(),
                    indexed,
                )?;
            }
        }
        if tick % options.digest_interval as i64 == 0 {
            trace_lines.push(replay_trace_line(tick, &session.sim, false));
        }
    }
    trace_lines.push(replay_trace_line(session.sim.tick, &session.sim, true));
    let final_digest = session.sim.digest();
    println!("replay digest: initial={initial_digest:016x} final={final_digest:016x}");
    println!(
        "replay executed: frames={total_frames} ticks={}",
        session.sim.tick
    );
    let unsupported: Vec<String> = unsupported_commands
        .iter()
        .enumerate()
        .filter(|(_, count)| **count != 0)
        .map(|(tag, count)| format!("0x{tag:02x}x{count}"))
        .collect();
    println!(
        "replay special commands: {}",
        if unsupported.is_empty() {
            "none unsupported".to_string()
        } else {
            format!("unsupported {}", unsupported.join(" "))
        },
    );

    if let Some(expected) = artifact.final_state {
        if let Some(player) = session
            .sim
            .player
            .and_then(|id| session.sim.objects.get(id))
        {
            println!("replay final-state comparison (rust - oracle):");
            let rust_terrain = i64::from(
                session
                    .terrain
                    .direct_height_world(player.x as i32, player.z as i32),
            );
            let oracle_terrain = i64::from(
                session
                    .terrain
                    .direct_height_world(expected.x as i32, expected.z as i32),
            );
            println!(
                "  terrain/AGL      rust_terrain={rust_terrain} oracle_terrain={oracle_terrain} rust_agl={} oracle_agl={}",
                player.alt - rust_terrain,
                expected.altitude - oracle_terrain,
            );
            let rows: [(&str, i64, i64); 13] = [
                ("x", player.x, expected.x),
                ("z", player.z, expected.z),
                ("altitude", player.alt, expected.altitude),
                ("vx", player.vx, expected.vx),
                ("vz", player.vz, expected.vz),
                ("vy", player.vy, expected.vy),
                ("yaw", i64::from(player.yaw), i64::from(expected.yaw)),
                ("pitch", i64::from(player.pitch), i64::from(expected.pitch)),
                ("roll", i64::from(player.roll), i64::from(expected.roll)),
                (
                    "rotor",
                    i64::from(player.dynamics.rotor_out),
                    expected.rotor,
                ),
                (
                    "collective_accum",
                    i64::from(player.dynamics.collective_eff),
                    expected.collective_accum,
                ),
                (
                    "gear_channel",
                    i64::from(player.dynamics.gear_channel),
                    expected.gear_channel,
                ),
                (
                    "stores_channel",
                    i64::from(session.sim.stores_rail),
                    expected.stores_channel,
                ),
            ];
            for (name, rust, oracle) in rows {
                // Positions and attitude angles are oracle 32-bit wrapping
                // lanes; raw u32 values near zero must not report a
                // 4-billion-count false mismatch.
                let delta = if matches!(name, "x" | "z" | "yaw" | "pitch" | "roll") {
                    i64::from((rust as i32).wrapping_sub(oracle as i32))
                } else {
                    rust - oracle
                };
                println!("  {name:16} rust={rust:12} oracle={oracle:12} delta={delta:+}");
            }
        }
    } else {
        println!("replay final-state comparison: artifact has no oracle final_state metadata");
    }

    if let Some(trace) = options.trace.as_ref() {
        let text = trace_lines.concat();
        if trace == "-" {
            print!("{text}");
            println!(
                "replay trace: {} checkpoint(s) written to stdout",
                trace_lines.len()
            );
        } else {
            std::fs::write(trace, text).map_err(|error| format!("write trace {}: {error}", trace))?;
            println!(
                "replay trace: {} checkpoint(s) written to {trace}",
                trace_lines.len()
            );
        }
    }
    if let Some(writer) = semantic_writer.as_mut() {
        writer
            .flush()
            .map_err(|error| format!("flush semantic trace: {error}"))?;
    }
    if let Some(trace) = options.event_trace.as_ref() {
        let text = event_lines.concat();
        if trace == "-" {
            print!("{text}");
            println!(
                "replay event trace: {} event(s) written to stdout",
                event_lines.len()
            );
        } else {
            std::fs::write(trace, text).map_err(|error| format!("write event trace {}: {error}", trace))?;
            println!(
                "replay event trace: {} event(s) written to {trace}",
                event_lines.len()
            );
        }
    }
    Ok(())
}
