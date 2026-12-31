//! The sim loop: 60hz locked tick, input consumption, trigger evaluation,
//! object update phases. Tick ordering is behavioral - input → triggers →
//! objects → cleanup mirrors the oracle's frame structure.

use crate::config::FlightTuning;
use crate::flight::{FlightInput, SinTable};
use crate::object::{object_flags, ObjectArena, ObjectId};
use crate::weapons::{WeaponSlot, WeaponStores};
use cg_mission::{
    position_units_for_feet as feet, signed_high_product, Effect, MoveFamily, Theater,
    TriggerRuntime, UnitRef,
};
#[cfg(test)]
use cg_mission::WorldState;

mod aircraft;
mod collisions;
mod destruction;
mod geometry;
mod ground;
mod ordnance;
mod player;
mod replay_control;
mod sound_events;
mod spawning;
mod targeting;
mod triggers;
mod tuning;

pub use tuning::{
    weapon_toggle, GameplayTuning, GroupTuning, TuningSide, TUNING_PERCENT_MAX,
    TUNING_PERCENT_MIN, TUNING_PERCENT_STEP,
};

pub use aircraft::{AircraftAiState, AircraftMoveVerb};
#[cfg(test)]
use aircraft::{
    wing_detection_radius, AIR_ENGAGEMENT_COLLECTIVE, AIR_GEAR_RAIL_STEP, AIR_ROTOR_RAIL_MAX,
    AIR_ROTOR_RAIL_STEP, AIR_ROUTE_COLLECTIVE, AIR_ROUTE_PITCH, AIRP_ROUTE_COLLECTIVE,
};
pub use ground::{
    player_ground_chassis_tick, player_ground_drive_lanes_tick, player_ground_manual_turret_tick,
    player_ground_turret_servo_chase, GroundMoveVerb, GroundWeapon, GroundAiState, PlayerGroundState,
};
use ground::GROUND_THREAT_NONPRIORITY_PENALTY;
pub(crate) use ground::GROUND_PITCH_SLOPE_THRESHOLD;
#[cfg(test)]
use ground::{
    TRACKED_AVOID_YAW_RATE, TRACKED_YAW_RATE_CONTROL, TURRET_FIRE_YAW_TOLERANCE,
    WHEELED_AVOID_STEER_CONTROL, WHEELED_SLOPE_STEER_CONTROL, WHEELED_STEER_CONTROL,
};
pub use ordnance::{
    cannon_fire_cadence_window, chase_player_weapon_servos, direct_fire_ballistic_drop,
    enhanced_rocket_solution_point_from_state, OrdnanceCollisionShape, BEAM_SNAP_CONE,
    BULLET_COLLISION_SHAPE, HELLFIRE_COLLISION_SHAPE, MISSILE_RADIUS, PROJECTILE_RADIUS,
    ROCKET_COLLISION_SHAPE, STINGER_COLLISION_SHAPE,
};
use ordnance::{chase_gun_servo, ObjectPhaseEvents, BULLET_IMPULSE, BULLET_PAYLOAD};
#[cfg(test)]
use ordnance::{
    ordnance_scan, ordnance_scan_with_type_profiles, GUN_AZIMUTH_SLEW, GUN_ELEVATION_SLEW,
    GUN_SERVO_BAND,
};
pub use player::{MpRespawnPoint, PlayerSlotState};
pub use spawning::MissileState;
pub use sound_events::{
    ground_vehicle_motion_sound_loop, DirectVoiceEvent, LandingCue, ObjectSoundLoop,
    PositionalSoundEvent, PositionalSoundSpec, AIRCRAFT_HIT_FEEDBACK_SOUND,
    ARTILLERY_WHISTLE_SOUND, GUN1_DIRECT_FIRE_SOUND,
    GUN2_DIRECT_FIRE_SOUND, LAND_EXPLOSION_SOUND, MISSILE_OBJECT_SOUND_LOOP,
    NPC_GEAR_RAIL_SOUND, PLAYER_GROUND_VEHICLE_SOUND_NUMBER, WATER_EXPLOSION_SOUND,
    WING_AUX_RAIL_SOUND, WING_DIRECT_FIRE_SOUND,
};
#[cfg(test)]
use targeting::case_d_detection_radius;
pub use targeting::{
    OwnerTargetTracking, ScanCandidateDiagnosis, ScanDiagnosticMode, ScanRejectReason,
    TargetMemory, TargetMemorySlot, DETECTION_RADIUS_BASE, DETECTION_RADIUS_MAX,
    DETECTION_RADIUS_MIN, DETECTION_RADIUS_PRIORITY_BONUS, LOS_RANGE_CUTOFF,
    LOS_STEP_THRESHOLD, MEMORY_SCAN_PRIORITY_PENALTY, OBJECT_TABLE_SLOTS,
    TARGET_MEMORY_SLOTS,
};

use geometry::{
    cannon_mount_position, efams_ordnance_attachment, internal_ordnance_attachment,
    ordnance_hardpoint_position, spawn_mount_displacement,
};
#[cfg(test)]
use triggers::SimWorld;

pub use destruction::{
    DeadTypeRegistration, ObjectTypeRegistration, AIRBORNE_DEATH_DEBRIS,
    AIRBORNE_FALL_ENTRY_DEBRIS, BUST_DEATH_DEBRIS,
    COLL_DEATH_DEBRIS, COLL_SECONDARY_DEBRIS, COLL_SINK_PER_TICK, DEBRIS_HP,
    GENERIC_GROUND_DEATH_DEBRIS, GROUND_DEATH_TIMER_TICKS, OBJECT_DEAD_FLAG, TOWR_FINAL_DEBRIS,
    TOWR_INITIAL_DEBRIS,
    TOWR_TILT_CAP, TOWR_TILT_PER_TICK, VEHICLE_DEAD_ACTIVATION_TICKS, VEHICLE_DEATH_DEBRIS,
    WATER_WRECK_SINK_PER_TICK,
};
use destruction::{DeathPhase, DestructionState, StructureMoveVerb};
#[cfg(test)]
use destruction::FIRE_SCALE;
pub const DEBRIS_AGE_CAP: i64 = 600;
/// TOSS gravity: `004388a1` computes `(3 * DAT_004a7dd8) sar 2` with
/// DAT_004a7dd8 = -1552, i.e. (-4656) >> 2 = -1164 per tick. Oracle debris
/// vertical-velocity traces step exactly -1164 per tick.
pub const DEBRIS_GRAVITY: i64 = -1164;

/// Oracle player scale copied from `DAT_00436224` into the cannon/hardpoint
/// attachment scalers. COMA.3DO authored attachment units convert with the
/// signed 16.16 `×scale >> 16` extraction.
pub const PLAYER_OBJECT_SCALE: i32 = 87_381;

/// Internal effect roles carried in the otherwise-unused `rotor` cell.
/// The oracle implements these through distinct per-type tick vectors; the
/// public object flags cannot represent them because the game-side effect
/// renderer consumes only its existing `EffectKind` table.
// Role zero is an ordinary template BOOM flipbook.
pub const EFFECT_ROLE_FIRE: i64 = 1;
pub const EFFECT_ROLE_SMOKE_EMITTER: i64 = 2;
pub const EFFECT_ROLE_SMOKE_CHILD: i64 = 3;
/// Invisible artillery area-effect spawner installed by oracle constructor
/// 004ac9f8. The object's `vx` lane is the recurrence countdown (oracle
/// `DAT_0049cd80`, initial value 0x1e0) and its `vz` lane is the remaining
/// recurrence count (oracle `DAT_00484d80`, initial value 0x32).
const EFFECT_ROLE_ARTILLERY_SPAWNER: i64 = 4;
/// Invisible inbound artillery round installed by oracle child constructor
/// 004acc1c. The object's `vx` lane is the 0x82-tick inbound-fall countdown;
/// when it expires the round lands and the land/water explosion spawns.
const EFFECT_ROLE_ARTILLERY_ROUND: i64 = 5;
/// Oracle constructor 004ac9f8 recurrence-countdown initial value 0x1e0:
/// the first inbound round spawns 480 ticks after strike invocation.
const ARTILLERY_INITIAL_DELAY_TICKS: i64 = 480;
/// Oracle constructor 004ac9f8 recurrence-count lane payload 0x32. The lane
/// decrements once per recurrence expiry and the strike parent dies when the
/// countdown reaches zero, so 49 inbound rounds spawn per strike.
const ARTILLERY_RECURRENCE_COUNT: i64 = 50;
/// Oracle child constructor 004acc1c inbound-fall countdown 0x82: each round
/// whistles for 130 ticks before the land/water explosion entry spawns the
/// visible blast.
const ARTILLERY_INBOUND_TICKS: i64 = 130;
/// Oracle artillery launch-report cooldown write (`DAT_004ac9f0 = 0x12c`).
/// This shared radio/message lane gates only the voice report at the start of
/// constructor 004ac9f8; the strike controller spawns whether or not that
/// report path runs.
const ARTILLERY_RADIO_REPORT_TICKS: u32 = 300;
/// Oracle class-5 handoff acknowledgement cooldown write
/// (`DAT_004ac9f0 = 0x78`). This is the same shared radio/message lane as
/// the artillery report but a separate 120-tick payload.
const WINGMAN_HANDOFF_REPORT_TICKS: u32 = 120;
/// Oracle cheat activation payload: sixty seconds at the 60 Hz simulation rate.
const UNIVERSE_FREEZE_TICKS: u32 = 60 * 60;
/// Spawn detection scales the type visibility radius by this byte-decoded factor.
const DETECTION_RADIUS_TYPE_SCALE: u32 = 80;
/// Terrain character bytes at or above this value are water in the oracle table.
const WATER_TERRAIN_CHARACTER_MIN: u8 = 240;

/// Byte-decoded smoke-child initial scale, sixteen times the fire scale.
const SMOKE_CHILD_INITIAL_SCALE: i64 = 1_398_096;
const SMOKE_CHILD_SCALE_STEP: i64 = 2_730;
const SMOKE_CHILD_RISE_STEP: i64 = 21_845;

/// Byte-decoded type-record collision geometry (collision-spec §6.2). All
/// values are object units after the oracle binder's signed `×0x15555 >> 16`
/// extent conversion. `coarse_radius` is type+0xa8 as copied into the
/// per-object radius array by ordinary structure spawn; `horizontal_radius`,
/// `lower_extent`, and `upper_extent` are type+0x90/+0x98/+0x9c.
#[derive(Debug, Clone, Copy)]
pub struct CollisionProfile {
    pub coarse_radius: i64,
    pub horizontal_radius: i64,
    pub lower_extent: i64,
    pub upper_extent: i64,
    /// Longitudinal half-extent of the model bounding box (nose-to-tail),
    /// same object units as the radii. The oracle cylinder test only ever
    /// uses the scalar horizontal radius, so for a long hull every flank
    /// is padded out to the vehicle's half-length; the player ground
    /// collision resolver uses these box extents for an oriented-rectangle
    /// test instead (player-ground-vehicles spec - circular radii are a
    /// helicopter-shaped fit). Not consumed by any oracle-parity path.
    pub half_length: i64,
    /// Lateral half-extent of the model bounding box (side-to-side).
    pub half_width: i64,
}

impl CollisionProfile {
    /// Type-record +0x94 vertical centre: `(upper+lower) sar 1`. This is the
    /// oracle's aim/camera target reference, not half the upper extent.
    pub fn vertical_center(self) -> i64 {
        (self.upper_extent + self.lower_extent) >> 1
    }

    /// Compatibility profile for test objects and dynamic spawns that do not
    /// have a mission type record. Mission-spawned objects must use their
    /// first-part 3DO header instead of this behavior-shaped approximation.
    pub fn fallback(behavior: crate::object::Behavior) -> Self {
        let ft = feet(1);
        let (radius, lower, upper) = match behavior {
            crate::object::Behavior::Structure => (45 * ft, -4 * ft, 45 * ft),
            crate::object::Behavior::Vehicle => (25 * ft, -2 * ft, 12 * ft),
            crate::object::Behavior::Helicopter | crate::object::Behavior::FixedWing => {
                (25 * ft, -12 * ft, 12 * ft)
            }
            _ => (10 * ft, -10 * ft, 10 * ft),
        };
        CollisionProfile {
            coarse_radius: radius,
            horizontal_radius: radius,
            lower_extent: lower,
            upper_extent: upper,
            // Fallback shapes are square: with no model bounds the honest
            // approximation of the cylinder is a box of the same radius.
            half_length: radius,
            half_width: radius,
        }
    }
}

fn object_key(index: u32, generation: u32) -> u64 {
    ((index as u64) << 32) | generation as u64
}

/// Unsigned dword arithmetic for the complete spawn-time detection radius
/// written to the oracle's per-object DAT_00469580 array.
fn spawn_detection_radius(type_visibility_radius: u32, object_flags: u32) -> u32 {
    let mut radius = type_visibility_radius
        .wrapping_mul(DETECTION_RADIUS_TYPE_SCALE)
        .wrapping_add(DETECTION_RADIUS_BASE as u32)
        .clamp(DETECTION_RADIUS_MIN as u32, DETECTION_RADIUS_MAX as u32);
    if object_flags & object_flags::HIGH_PRIORITY_TARGET != 0 {
        radius = radius.wrapping_add(DETECTION_RADIUS_PRIORITY_BONUS as u32);
    }
    radius
}

/// Blast-pulse installation marker written to the `blast_radius` lane at
/// spawn. The payload and pulse rate are byte-verified template data: each
/// pulse subtracts the explosion object's template hitpoints, and pulse
/// expiry reloads from the template BOOM move rate (ai-behavior-spec §9.4).
/// Victim selection no longer reads this value - the oracle cylinder scan
/// sums byte-extracted explosion/victim type radii and extents
/// (damage-model-spec §4.3); the lane remains only as the blast-tick
/// installation marker the pulse cadence gates on.
const BLAST_RADIUS: i64 = feet(30);

const ORACLE_GRAVITY: i64 = -1552;
/// Object-coordinate domain in object-position units. The visual
/// heightfield repeats every 1024 cells (2^29 units), but POS object
/// positions, script waypoint positions, and oracle dword subtraction span
/// the full signed 32-bit torus - eight terrain repeat segments
/// (position-units-spec §1).
const WORLD_WRAP: i64 = 1i64 << 32;
/// Unified oracle position table size: 160 waypoint-grid entries plus the
/// object-position namespace starting at 0xa0.
const POSITION_TABLE_ENTRIES: usize = 256;
/// Byte-verified WAYP proximity capture range in oracle position units.
pub const WAYPOINT_CAPTURE_RANGE: i64 = feet(800) + 1;
fn wrapped_position_delta(delta: i64) -> i64 {
    let wrapped = delta.rem_euclid(WORLD_WRAP);
    if wrapped >= WORLD_WRAP / 2 { wrapped - WORLD_WRAP } else { wrapped }
}

/// Add a displacement to an oracle object-position dword. Object positions
/// are signed 32-bit lanes even though the independent object struct stores
/// them widened; the low bit pattern wraps exactly as the oracle arrays do.
fn wrapped_position_add(position: i64, delta: i64) -> i64 {
    crate::object::object_position_add(position, delta)
}

/// Oracle octagonal ground-plane distance in object-position units. The
/// oracle compares raw dword deltas against capture radii and trigger
/// distance operands with no scaling of any kind (byte decode at
/// 0x004ab0b1–0x004ab0d8, position-units-spec §2.2) - there is no
/// compressed/uncompressed split. The absolute-value helper is the
/// oracle's truncating sign-xor form: exact for positive inputs and one
/// low for negative inputs.
fn oracle_ground_distance(dx: i64, dz: i64) -> i64 {
    let dx = wrapped_position_delta(dx);
    let dz = wrapped_position_delta(dz);
    let ax = dx ^ (dx >> 63);
    let az = dz ^ (dz >> 63);
    let major = ax.max(az);
    let minor = ax.min(az);
    major + 5 * (minor >> 4)
}

/// Per-tick player input - the multiplayer exchange unit. Flight axes are
/// semantic per-mille; conversion to oracle units happens once inside
/// the physics. Keybind mapping is the shell's problem.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimInputs {
    pub flight: FlightInput,
    /// Trigger-held level - the oracle's packed control byte bit 0x80.
    /// Cannon tests this level directly; ordnance does not.
    pub trigger: bool,
    /// Count of fire keypress events entering this simulation quantum - the
    /// oracle input-count bytes that accumulate into the modulo-16 fire
    /// quantum nibble. This is deliberately separate from the held level so
    /// a tap shorter than one host frame is still latched, and so keyboard
    /// typematic repeat can queue multiple ordnance events.
    pub trigger_events: u32,
    /// Edge-triggered direct weapon selection. Key decoding belongs to the
    /// shell/game layer; multiplayer stepping consumes only this semantic command.
    pub weapon_select: Option<WeaponSlot>,
    /// Edge-triggered signed weapon-cycle command (+1 next, −1 previous).
    pub weapon_cycle: i32,
    /// Edge-triggered circular target-scan command.
    pub target_cycle: bool,
    /// Edge-triggered target-lock break command (oracle Backspace).
    pub target_break: bool,
    /// Edge-triggered TM heading mode select (oracle O key): clears both
    /// the memory (0x40) and priority (0x80) targeting mode bits.
    pub tm_heading: bool,
    /// Edge-triggered TM priority mode select (oracle P key): sets the
    /// priority bit and clears the memory bit.
    pub tm_priority: bool,
    /// Edge-triggered TM mode toggle (oracle Q key): when the memory bit is
    /// clear, toggles the priority bit; always clears the memory bit.
    pub tm_toggle: bool,
    /// Edge-triggered plain Tab: enters TM-HOLD memory mode and queues the
    /// immediate one-shot memory rebuild/cycle (oracle bit 0x20 semantics).
    pub tm_hold: bool,
    /// Edge-triggered Ctrl/Alt-modified Tab: enters TM-HOLD memory mode
    /// without the immediate memory rebuild.
    pub tm_hold_modified: bool,
    /// Edge-triggered rotor/engine actuator command (oracle Alt+E, control
    /// byte 6 bit 0x02 for that tick).
    pub rotor_toggle: bool,
    /// Edge-triggered landing-gear actuator command (oracle G key, control
    /// byte 6 bit 0x01 for that tick).
    pub gear_toggle: bool,
    /// Input-owned altitude-lock/external-target level (oracle control byte
    /// 6 bit 0x10). Unlike the Vertical Stabilizer configuration bit 0x20,
    /// this is live mapper state sampled with the input generation.
    pub altitude_lock: bool,
    /// Edge-triggered weapon-bay/stores actuator command (oracle F/backslash,
    /// control byte 6 bit 0x04 for that tick).
    pub stores_toggle: bool,
    /// Edge-triggered team-mate order number posted through packed control
    /// command tag 0x0c. Key decoding belongs to the host modal; multiplayer
    /// stepping consumes only this semantic command.
    pub wingman_order: Option<u32>,
    /// Count of waypoint-cycle (oracle W, scan 0x11) keypress events this
    /// quantum. The input mapper caps three per frame; the sim queues the
    /// count and the object phase consumes one 0x20 quantum every four
    /// ticks, advancing the player waypoint cursor (targeting-spec §11).
    pub waypoint_cycle_events: u32,
    /// Edge-triggered end-of-mission command - the semantic-input analogue
    /// of packed control command tag 0x0f. The oracle input mapper emits
    /// that command for the objective-banner E key and BAR0 ABRT; caseD
    /// consumes it by latching the end-of-mission sequence.
    pub end_mission_command: bool,
    /// Packed post-assist oracle control frame for `.REC` replay. When set,
    /// flight/targeting/fire inputs are interpreted from these bytes and the
    /// semantic input-mapper fields above are ignored; `process_controls`
    /// must not run a second assist pass on them.
    pub oracle_control: Option<crate::replay::OracleControlFrame>,
    /// Semantic ground-vehicle control sample for the player-driven ground
    /// platform (player-ground-vehicles spec §3). Single-player hosts fill
    /// this directly; multiplayer and replay sessions instead carry the same
    /// input inside the packed oracle bytes, which the scan turn decodes
    /// first. The field is platform-inert for aircraft: nothing reads it
    /// unless the player object is a ground vehicle.
    pub ground: crate::vehicle::GroundControlInput,
}

/// Oracle `KA` team-mate state used by the in-flight orders menu: no usable
/// wingman object was initialized, the most recently initialized wingman is
/// down, or that wingman is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WingmanTeamState {
    Unavailable,
    Down,
    Active,
}

/// Services the flight model needs from the world: tuning data, the sine
/// table, and a terrain height probe in world units. The sampler is a
/// world service injected by the host - the sim never knows what a
/// renderer is.
pub struct FlightServices {
    pub tuning: FlightTuning,
    pub sin_table: SinTable,
    pub terrain_height: Box<dyn Fn(i32, i32) -> i32>,
    /// Terrain character/type byte probe at the oracle's truncating cell
    /// coordinate (unlike the nearest-cell direct height reader). Values
    /// >= 0xf0 are the special/water class; absent probes conservatively
    /// mean land.
    pub terrain_character: Option<Box<dyn Fn(i32, i32) -> u8>>,
}

/// Physical-forward bearing helper - angle in 2^32-turn units whose object
/// nose vector `(-sin yaw, -cos yaw)` points along the world vector `(x,z)`.
/// Positive longitudinal in the oracle rotator is aft, so this is not
/// `atan2(x,z)`: it is the opposite polar angle. The oracle computes angles
/// through the `00453c63` interpolation tables; oracle call sites pass the
/// self-minus-target lanes, i.e. `ecx = -x`, `eax = -z` here.
fn bearing32(x: i64, z: i64) -> u32 {
    if x == 0 && z == 0 {
        return 0;
    }
    crate::helicopter_dynamics::oracle_vector_angle(
        (x as i32).wrapping_neg(),
        (z as i32).wrapping_neg(),
    )
}

/// Signed elevation angle (2^32-turn units, positive = upward) of rise
/// `dy` over horizontal distance `horiz`, plus the octagonal slant
/// magnitude - the oracle `00453c63` contract for the vertical channel.
/// The oracle angle lane is `ecx = dy`, `eax = horiz`.
fn elevation32(dy: i64, horiz: i64) -> (i32, i64) {
    let slant = horiz.max(dy.abs()) + 5 * (horiz.min(dy.abs()) >> 4);
    if dy == 0 && horiz == 0 {
        return (0, slant);
    }
    let angle =
        crate::helicopter_dynamics::oracle_vector_angle(dy as i32, horiz as i32);
    (angle as i32, slant)
}

/// Oracle octagonal horizontal magnitude of (dx, dz) with the sign-xor
/// pseudoabs idiom, in plain object units (no trigger-scale expansion).
fn octagonal_hdist(dx: i64, dz: i64) -> i64 {
    let ax = dx ^ (dx >> 63);
    let az = dz ^ (dz >> 63);
    ax.max(az) + 5 * (ax.min(az) >> 4)
}

/// Exact ECX magnitude companion of oracle vector-angle `00453c63`: both
/// inputs are arithmetic-halved, magnitudes use the carryless xor pseudoabs,
/// and the result is `2 * (major + 5*(minor>>4))`.
fn oracle_vector_magnitude(ecx_in: i32, eax_in: i32) -> i32 {
    let ecx_half = ecx_in >> 1;
    let eax_half = eax_in >> 1;
    let ecx_mag = (ecx_half ^ (ecx_half >> 31)) as u32;
    let eax_mag = (eax_half ^ (eax_half >> 31)) as u32;
    let major = ecx_mag.max(eax_mag);
    let minor = ecx_mag.min(eax_mag);
    (2u32.wrapping_mul(major.wrapping_add(5u32.wrapping_mul(minor >> 4)))) as i32
}

/// Oracle sign-xor pseudoabs: exact for positive inputs, one low for
/// negative inputs - part of byte-compatible behavior (collision-spec §1).
fn pseudoabs(value: i64) -> i64 {
    value ^ (value >> 63)
}

/// Signed dword subtraction in the oracle object-position lanes. Object
/// positions are widened to i64 inside this implementation, but oracle scan,
/// LOS, weapon-solution, and collision arithmetic begins from their low 32
/// bits exactly as the oracle arrays do.
#[inline]
fn position_delta32(target: i64, reference: i64) -> i32 {
    (target as i32).wrapping_sub(reference as i32)
}

/// Thirty-two-bit oracle pseudoabs: `signbits(v) XOR v`, exact for positive
/// inputs and `abs(v)-1` for negative inputs, interpreted as unsigned.
#[inline]
pub(crate) fn pseudoabs32(value: i32) -> u32 {
    (value ^ (value >> 31)) as u32
}

/// Exact type-record narrow phase from collision-spec §1.3: the strict
/// radius-cube prefilter intersected with the upright octagonal cylinder.
/// `dy` is subject origin minus victim origin. The return value is the
/// oracle scan's vertical class: 1 for the above/aircraft path, 0 for the
/// below path.
fn collision_cylinder_hit(
    dx: i64,
    dz: i64,
    dy: i64,
    subject: CollisionProfile,
    victim: CollisionProfile,
    subject_aircraft: bool,
) -> Option<i64> {
    let coarse = victim.coarse_radius + subject.coarse_radius;
    if !(pseudoabs(dx) < coarse && pseudoabs(dz) < coarse && pseudoabs(dy) < coarse) {
        return None;
    }
    if octagonal_hdist(dx, dz) > victim.horizontal_radius + subject.horizontal_radius {
        return None;
    }
    if dy >= 0 {
        // In the oracle this shortcut is keyed on aircraft object slots 0–9.
        // This arena does not reserve those slots, so the behavior class is
        // the host-independent representation of the same aircraft object.
        if subject_aircraft || dy + subject.lower_extent <= victim.upper_extent {
            return Some(1);
        }
    } else if dy + subject.upper_extent >= victim.lower_extent {
        return Some(0);
    }
    None
}

/// Oracle proportional/saturated steering step (guided-weapons-spec §3.3):
/// half-error correction inside the proportional band, saturated constant
/// rate outside it. All angles are 2^32-turn units in wrapping i32
/// arithmetic; returns the corrected angle.
fn steer_angle(current: i32, desired: i32, band: i32, saturation: i32) -> i32 {
    let err = current.wrapping_sub(desired);
    if err.abs() < band {
        current.wrapping_sub(err >> 1)
    } else if err >= band {
        current.wrapping_sub(saturation)
    } else if err <= -band {
        current.wrapping_add(saturation)
    } else {
        current
    }
}

/// Oracle artillery recurrence perturbation (004acb1a..004acb47). One
/// master-RNG draw per axis is sign-folded and self-multiplied, so scatter
/// magnitude clusters quadratically toward the impact centre while direction
/// stays sign-symmetric: the perturbation is the signed product's high part
/// shifted down, `(draw * fold(draw)) >> 38` in object-position units.
fn artillery_scatter_perturb(draw: u32) -> i64 {
    let signed_draw = draw as i32;
    let folded = if signed_draw < 0 { !signed_draw } else { signed_draw };
    (signed_draw as i64 * folded as i64) >> 38
}

fn ground_direct_fire_sound(weapon: GroundWeapon) -> Option<PositionalSoundSpec> {
    match weapon {
        GroundWeapon::Gun1 | GroundWeapon::Gun4 => Some(GUN1_DIRECT_FIRE_SOUND),
        // The naval gun modes discharge through the same 004a8ac5 tracer
        // constructor family as GUN1.
        GroundWeapon::Nanu | GroundWeapon::Shal => Some(GUN1_DIRECT_FIRE_SOUND),
        GroundWeapon::Gun2 => Some(GUN2_DIRECT_FIRE_SOUND),
        GroundWeapon::None | GroundWeapon::Gun3 => None,
    }
}

/// Per-player oracle kill-stat counters (`DAT_0043a6b0` through
/// `DAT_0043a7c4`, seven dword arrays of ten). `mission_objectives` is the
/// co-op per-player target counter; single-player scoring instead reads the
/// global objective-lane depletion. `targets` are high-priority bad-team
/// victims (flags 0x40+0x20) and `others` ordinary bad-team victims (0x40
/// without 0x20); both are enemy kills for career accumulation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerKillStats {
    pub mission_objectives: u32,
    pub targets: u32,
    pub others: u32,
    pub neutral: u32,
    pub fratricide: u32,
    pub player_kills: u32,
    pub deaths: u32,
}

/// Presentation-only kill report emitted once per victim at the oracle
/// kill-bookkeeping point. Carries the attribution lanes as simulation
/// output for observer feeds; hosts must never read it back into the sim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KillEvent {
    /// Object-table slot of the victim; values below 10 are player lanes.
    pub victim_slot: u32,
    /// Attacker owner-link slot whose fatal damage charged the kill;
    /// values below 10 are player lanes. Equals the victim slot for
    /// suicide/self damage and uncharged destruction.
    pub attacker_slot: i64,
    /// Victim type-table index at destruction — hosts resolve display names.
    pub victim_type_index: u32,
    /// Victim instance flags at fatal damage (team/priority scanner bits).
    pub victim_flags: u32,
    /// Attacker owner slot resolved to a registered wingman object.
    pub attacker_wingman: bool,
    /// Victim object is a registered wingman.
    pub victim_wingman: bool,
}

impl PlayerKillStats {
    pub fn enemy_kills(self) -> u32 {
        self.targets.saturating_add(self.others)
    }
}

/// Consume-once wingman event mailbox (oracle `DAT_0042e1bc` analogue).
/// Trigger evaluation consumes through an immutable world adapter while
/// deliberately clearing the mailbox as a side effect, so the cell is
/// interior mutability by contract - `Sim` is single-threaded and the
/// oracle's mailbox is plain global memory, not a synchronization point.
#[derive(Debug)]
struct WingmanEventMailbox(std::cell::Cell<u32>);

impl WingmanEventMailbox {
    fn new() -> Self {
        Self(std::cell::Cell::new(0))
    }

    fn post(&self, bits: u32) {
        self.0.set(bits);
    }

    fn bits(&self) -> u32 {
        self.0.get()
    }

    /// Consume-once semantics: true only when the mailbox currently equals
    /// `id`; on true the mailbox clears.
    fn consume(&self, id: i64) -> bool {
        if self.0.get() == id as u32 {
            self.0.set(0);
            true
        } else {
            false
        }
    }
}

/// `DAT_004aa7a8` per-object paint timers. `Cell` entries let the oracle
/// LOS helper retain its byte-level side effect even when invoked from an
/// immutable scan context; access remains single-threaded and deterministic
/// like the rest of `Sim`.
#[derive(Debug)]
struct PaintTimers([std::cell::Cell<u8>; OBJECT_TABLE_SLOTS as usize]);

impl PaintTimers {
    fn new() -> Self {
        Self(std::array::from_fn(|_| std::cell::Cell::new(0)))
    }

    fn get(&self, index: u32) -> u8 {
        self.0.get(index as usize).map(std::cell::Cell::get).unwrap_or(0)
    }

    fn set(&self, index: u32, value: u8) {
        if let Some(cell) = self.0.get(index as usize) {
            cell.set(value);
        }
    }

    /// LOS-helper paint write: the byte is set to 3 on observation.
    fn paint(&self, index: u32) {
        self.set(index, 3);
    }

    /// Every-8 object-behavior decrement; zero is the saturation point.
    fn decay(&self) {
        for cell in &self.0 {
            let value = cell.get();
            if value != 0 {
                cell.set(value - 1);
            }
        }
    }

    fn values(&self) -> impl Iterator<Item = u8> + '_ {
        self.0.iter().map(std::cell::Cell::get)
    }
}

/// The simulation machine. Everything deterministic multiplayer stepping
/// synchronizes, everything replay capture records, lives here.
pub struct Sim {
    pub objects: ObjectArena,
    pub tick: i64,
    pub player: Option<ObjectId>,
    pub triggers: Option<TriggerRuntime>,
    /// Flight services - present whenever helicopters can fly.
    pub flight: Option<FlightServices>,
    /// Coarse mip-level terrain probe used only by NPC aircraft avoidance.
    /// Kept separate from the direct contact probe because the oracle reads
    /// DAT_004291cc mip memory rather than DAT_004291c4 level-0 contact data.
    pub terrain_avoidance_height: Option<Box<dyn Fn(i32, i32) -> i32>>,
    /// Bilinear terrain sampler (oracle 0042caf6) used exclusively by
    /// `ground_contact_align` (004a82f1), whose five probes all call that
    /// reader - including the in-flight NPC contact path. Kept separate
    /// from `flight.terrain_height`, the direct packed-cell reader the
    /// clearance/lift probes consume.
    pub ground_contact_height: Option<Box<dyn Fn(i32, i32) -> i32>>,
    /// Ticks since last CLEA - the trigger counter baseline.
    counter_baseline: i64,
    /// Effects emitted this tick, drained by the game layer.
    pending_effects: Vec<Effect>,
    /// Mission end state: 0 running, 1 won, 2 ended, 3 lost - mirrors the
    /// oracle's WIN/LOSE/END state writes.
    pub mission_state: i32,
    /// Oracle `DAT_004b3ba0 == 2` latch: end-of-mission sequencing has run
    /// (trigger END or packed control command 0x0f). This is separate state
    /// from the win/lose latches in the oracle, so a won mission still
    /// reaches the ended branch once the pilot's end command lands. While
    /// set, the caseD ended block at `LAB_004aabb4` consumes one
    /// master-stream draw per object tick.
    mission_ended: bool,
    /// Player route waypoints in object/world units. The host converts
    /// mission script coordinates (eighths of a terrain cell) before
    /// installing this list.
    pub player_waypoints: Vec<(i64, i64)>,
    /// NPC route groups keyed by ASCII group letter, in the same object/world
    /// units as player_waypoints. These positions are virtual trigger targets,
    /// not spawned objects.
    pub npc_waypoints: Vec<(u8, Vec<(i64, i64)>)>,
    /// Highest player A-route ordinal latched so far. This is presentation
    /// state for the moving-map/route cue only; trigger WAYP semantics use
    /// the independent sticky bitmap below, not ordered route progression.
    pub highest_waypoint: usize,
    /// Active player route ordinal (the oracle's per-player route cursor
    /// copied into DAT_0045ffac for the HUD). It starts at A1 ordinal zero
    /// and advances only when the player is inside that active waypoint's
    /// capture radius; the final occupied waypoint links back to zero.
    pub active_waypoint: usize,
    /// Waypoint capture radius in oracle position units.
    pub waypoint_capture_radius: i64,
    /// Oracle unified position table. Entries 0..160 are the ten-per-letter
    /// A..P waypoint grid; entries 0xa0..0xff are object positions keyed by
    /// object group byte. Unpopulated oracle entries read as zero.
    position_table: cg_mission::OraclePositionTable,
    /// Sticky WAYP bitmap. Bit index follows the oracle packing
    /// `mover_group * 256 + position_designator`.
    waypoint_latches: [u64; POSITION_TABLE_ENTRIES],
    /// Initial group populations captured after mission spawn. Oracle ALIV/
    /// INTA/DEST/KILL conditions compare these fixed populations against
    /// once-only kill bookkeeping rather than scanning live objects.
    initial_group_population: std::collections::HashMap<u32, u32>,
    group_population_captured: bool,
    /// Mission wind timeline in script ticks. The host copies the .MIS wind
    /// section here verbatim after parsing.
    pub wind_segments: Vec<cg_mission::WindSegment>,
    /// Byte-decoded wind gust state consumed by windsocks and, eventually,
    /// object advection/precipitation.
    pub wind: cg_mission::WindState,
    /// Oracle active-player count `DAT_0040eb48`. cg-core missions are
    /// normally single-player; hosts can raise this before mission start to
    /// select the oracle multiplayer respawn branch once that initializer is
    /// bound.
    pub active_player_count: u32,
    /// Master switch for player/helicopter collision damage and response.
    /// When false (`--collisions-off`): terrain impacts cost no hull or
    /// gear health (the positional land clamp still holds, while water
    /// damping/submersion continues without hull loss), and object impacts
    /// apply neither the momentum impulse nor the cadenced damage - the
    /// helicopter flies through buildings. Testing affordance only.
    pub collisions_enabled: bool,
    /// Lobby modifiers locked into the mission at build time
    /// (`StartInfo.modifiers`, identical on every peer). `Default`
    /// reproduces unmodified oracle behavior.
    pub modifiers: SimModifiers,
    /// Player aircraft behavioral profile - the per-aircraft parameter set
    /// consumed by the caseD integrator, targeting scan/lock gates, and
    /// cannon fire control. Construction input through
    /// `MissionBuildOptions`; `COMANCHE` reproduces oracle behavior
    /// bit-exactly. Once aircraft selection exists this must be identical
    /// on every multiplayer peer, like gameplay tuning.
    pub player_vehicle: crate::vehicle::VehicleProfile,
    /// Full player platform selection. Aircraft selections keep this in
    /// lockstep with `player_vehicle`; ground selections leave the legacy
    /// airframe at the stock compatibility profile and branch explicitly at
    /// player behavior seams. Construction input only - deliberately outside
    /// the digest schema, exactly like `player_vehicle`.
    pub player_platform: crate::vehicle::PlayerPlatform,
    /// Per-slot weapon stores. Mission headers replace the representative
    /// defaults with their explicit loadout counts when a mission is loaded.
    pub weapons: WeaponStores,
    /// Untruncated mission loadout counts used as FARP service caps. The
    /// cannon cap is the full dword; non-cannon service consumes only each
    /// cap's low byte, matching the oracle depot cascade.
    pub weapon_capacity: WeaponStores,
    /// True for exactly the tick in which the FARP cascade serviced one
    /// weapon family. The game layer consumes this as the positional
    /// warnlock.wav feedback pulse (oracle packed sound AX=0x0e05).
    pub rearm_service_pulse: bool,
    /// Current player landing-support cue state from the object scan. None
    /// unless the gear underside is above a scanned landable support object.
    pub landing_cue: Option<LandingCue>,
    /// caseD object-collision decisions produced in-turn on the subject's
    /// entry lanes (the `call 0044fccd` at 004ac502 inside the verb),
    /// drained by `resolve_helicopter_object_collisions` each tick so the
    /// deferred responses land and the stale-lane rescan skips them.
    pub(super) deferred_case_d_collisions: Vec<(u32, collisions::DeferredCaseDCollision)>,
    /// Packed special command consumed from the current replay input frame.
    /// This is reporting state for the host; unsupported tags are inert in
    /// cg-core rather than being interpreted as cyclic input.
    pub replay_command: Option<crate::replay::OracleSpecialCommand>,
    /// Set when `replay_command` has no implemented cg-core behavior.
    pub unsupported_replay_command: Option<crate::replay::OracleSpecialCommand>,
    /// Live objects using the oracle WING move behavior. Registration preserves
    /// the object-phased command consumer gate used by the fixed-wing brain and
    /// the built-in WING trigger conditions.
    wingman_objects: Vec<ObjectId>,
    /// DAT_00449b3c analogue: last wingman-order command posted by packed
    /// control command 0x0c, awaiting a WING object's 16-tick decision pass.
    wingman_command_mailbox: u32,
    /// DAT_0042e1b8 analogue: last nonzero command accepted by a WING object.
    last_wingman_command: u32,
    /// DAT_004a7d80 analogue: player-designated team-handoff target slot.
    /// The oracle keeps the slot nonnegative while the handoff is active and
    /// resets it to -1 only when consumption finds the target bits invalid.
    wingman_handoff_target: i64,
    /// Object-bound copy of the command accepted by `service_wingman_mailbox`.
    /// The oracle consumes the mailbox inside the winning WING object's own
    /// behavior call; this handoff preserves which object performs that work.
    wingman_behavior_command: Option<(ObjectId, u32)>,
    /// DAT_0042e1b0/b4 analogue: command-created hold/formation destination.
    wingman_command_goal: (i64, i64),
    /// DAT_0042e1a8/ac analogue: initial wingman base destination copied by
    /// the WING spawn hook and used by return-to-base orders.
    wingman_base_goal: (i64, i64),
    /// DAT_0042e1bc analogue: consume-once event dword read by the WING
    /// trigger condition. Interior-mutable because trigger evaluation
    /// receives the sim through an immutable WorldState adapter while
    /// deliberately clearing the mailbox as a side effect.
    wingman_event_mailbox: WingmanEventMailbox,
    /// Current oracle-numbered weapon-class slot. Initialization follows
    /// the oracle input mapper: first nonzero loadout availability in
    /// cannon → rockets → Stinger → Hellfire order, falling back to artillery.
    pub selected_weapon: WeaponSlot,
    /// Player's current target object handle. This is the independent-Rust
    /// analogue of the oracle's per-object current-target slot.
    pub current_target: Option<ObjectId>,
    /// Oracle previous-target slot: the priority scan's skip-list entry,
    /// suppressing immediate A/B oscillation on repeated priority cycling.
    pub previous_target: Option<ObjectId>,
    /// TM-HOLD memory mode bit (oracle control byte bit 0x40). While set,
    /// Enter cycles memory slots instead of performing a fresh world scan.
    pub tm_memory_mode: bool,
    /// TM priority mode bit (oracle control byte bit 0x80). Selects the
    /// two-pass priority acquisition scan when memory mode is clear.
    pub tm_priority_mode: bool,
    /// One-shot memory rebuild request - oracle bit 0x20, set by plain Tab
    /// and consumed at the end of the targeting update.
    tm_memory_scan_pending: bool,
    /// Queued target-scan count - the high nibble of the oracle's packed
    /// control byte. Enter accumulates; the scan consumes at most one every
    /// four ticks.
    queued_target_scans: u32,
    /// Queued W waypoint-cycle count - semantic-input lane mirroring the
    /// 0xe0 bits of packed control byte 5. The object phase consumes one
    /// 0x20 quantum every four ticks (targeting-spec §11).
    queued_waypoint_cycles: u8,
    /// Player target memory - exactly six slots.
    pub target_memory: TargetMemory,
    /// Player owner lane of the oracle target-tracking cache. Values are
    /// written only by successful every-8 refreshes and queued-scan
    /// completion; lock loss deliberately leaves both position and valid
    /// byte untouched.
    pub owner_target_tracking: OwnerTargetTracking,
    /// DAT_004aa7a8 per-object paint timers. Cell entries let the oracle
    /// LOS helper retain its byte-level side effect even when invoked from
    /// an immutable scan context; access remains single-threaded and
    /// deterministic. Object AI reset state is zero.
    paint_timers: PaintTimers,
    /// Oracle per-unit state bytes (`DAT_00462188` analogue): set to 1 when
    /// the unit's target scan locks a target at least once. Sticky until
    /// mission reset - the SEES latch.
    unit_scan_state: [u8; 64],
    /// Oracle relational awareness bits (`DAT_004621c8` analogue): row per
    /// observer unit, bit per target unit, set when the observer's scan
    /// locks that target. Sticky until mission reset - the ENCO latch.
    relational_bits: [u64; 64],
    /// Oracle per-unit damage-event bytes (`DAT_004623c8` analogue): set
    /// when the central damage body damages any object in that mission
    /// group. Sticky until mission reset - the ATTA latch.
    unit_attacked: [u8; 64],
    /// Oracle low-nibble fire-event quantum count (`DAT_0046ed84` & 0x0f),
    /// accumulated modulo 16 from input events. Ordnance consumes one per
    /// tick; an accepted cannon shot clears them all.
    fire_quanta: u32,
    /// Player DAT_004a6d80 analogue: cannon-fire noise/signature byte. An
    /// accepted cannon shot writes 4; even object-phase ticks decrement it
    /// saturating at zero. While nonzero it adds 0x18fff9c to the dynamic
    /// caseD detection radius.
    cannon_signature_timer: u8,
    /// Player DAT_004aa2d0 analogue: special-command-5 signature
    /// suppression lane, written to 900 on activation. While nonzero the
    /// dynamic detection radius is 0. The oracle decrements this lane every
    /// four object-phase ticks; this host deliberately removes that decay
    /// (a product decision - the cheat menu owns the off edge), so the lane
    /// is a binary state rather than a countdown.
    signature_suppression_countdown: u32,
    /// Transient command packet latch. The oracle command dispatcher writes
    /// the 900 count inside caseD after that tick's countdown-decay
    /// position, so the input boundary must not expose the write early.
    signature_suppression_pending: bool,
    /// Oracle DAT_00449b34 freeze-time lane. While nonzero, `sim_frame_step`
    /// invokes behavior vectors only for object slots 0..10 instead of the
    /// full 0x800-slot table. The first ten slots are the oracle's
    /// dynamic/player allocation lane; mission objects and already-live
    /// ordnance in higher slots remain frozen. The oracle decrements this
    /// lane at object-phase entry; this host deliberately removes that
    /// decay, so the lane is a binary state rather than a countdown.
    universe_freeze_countdown: u32,
    /// Transient cheat-command latch. caseD writes DAT_00449b34 inside the
    /// object behavior pass, after that frame's object-entry countdown gate
    /// has already selected the full/truncated scan. The host input boundary
    /// therefore cannot expose the write to that intervening gate.
    universe_freeze_pending: bool,
    /// Stores-rail position (`DAT_00490d80`): 0 retracted, 0x40000000 fully
    /// presented. Internal ordnance cannot launch below the maximum.
    pub stores_rail: u32,
    /// Rail animation-request/state bit (control byte bit 0x04). While set
    /// the rail steps ±0x01000000 per tick.
    rail_animating: bool,
    /// Rail travel-direction reversal bit (`DAT_004a3580` & 0x02). Clear
    /// drives the rail open, set drives it closed.
    rail_reversing: bool,
    /// Pending hardpoint class byte (`DAT_004aa7d0`): the internal-ordnance
    /// class latched while the bay animates open. Effective queue depth one.
    pending_hardpoint: Option<WeaponSlot>,
    /// Hardpoint alternation counter (`DAT_004a3580` & 1 in the oracle) -
    /// advanced by every processed internal-ordnance quantum, including
    /// closed-rail retries. The oracle byte is boolean parity across two
    /// rails; the player vehicle profile generalizes the modulus to the
    /// airframe's hardpoint count. Values for the stock count of two are
    /// exactly the oracle parity sequence.
    hardpoint_counter: u32,
    /// Shared radio/message cooldown (`DAT_004ac9f0`). Artillery constructor
    /// 004ac9f8 uses this lane only to suppress repeated launch voice reports;
    /// it is never an artillery acceptance or re-fire gate. Class-5 team
    /// handoff writes the shorter oracle acknowledgement payload in the same
    /// lane. Kill reports use the oracle global too but are not wired here.
    radio_message_countdown: u32,
    /// Host-maintained analogue of the oracle constructor's scan for the
    /// trigger/instructor sample in the mixer voices. Presentation-only input
    /// state; it gates radio-report emission but never fire acceptance.
    pub instructor_mixer_voice_active: bool,
    /// Mission-header copilot byte (`DAT_00436222`). The oracle loader keeps
    /// only the low byte; zero enables copilot voice reports and any nonzero
    /// value suppresses them.
    pub copilot_byte: u8,
    /// Active player-lane EFAMS flag (`DAT_0043621f` in single-player):
    /// EFAMS Hellfires use external attachments and bypass the stores-rail
    /// gate entirely. In multiplayer this workspace value is swapped per
    /// lane; `mission_efams` remains the mission/NPC baseline.
    pub efams: bool,
    /// Mission-level EFAMS baseline used by NPC detection logic. Player
    /// lanes may override their own boundaries in multiplayer without
    /// leaking local-lane state into shared NPC scans.
    pub mission_efams: bool,
    /// Host gameplay enhancement installed once at mission setup
    /// (`[enhancements] enhanced_rockets` in the host config file, or the
    /// lobby START modifiers in multiplayer). When true the player rocket
    /// fire-control solution gains bounded launch-offset channels - ±1.5°
    /// pitch and ±0.5° yaw - refreshes every four ticks, slews both rocket
    /// aim servos faster, and launches on the fire-control offsets. Player-fired
    /// rockets then track the exact object locked at launch toward the
    /// target's vertical centre with a cheap constant-velocity lead, and all
    /// rockets scan object collision every tick rather than only on
    /// the oracle four-tick integration cadence; when false every rocket code
    /// path is bit-identical to stock. Not part of
    /// the sim digest - it is setup configuration every peer resolves
    /// identically before tick 0.
    pub enhanced_rockets: bool,
    /// Host gameplay enhancement installed once at mission setup
    /// (`[enhancements] enhanced_cannon` in the host config file, or the
    /// lobby START modifiers in multiplayer). When true the player cannon
    /// fire-control solution probes the solved ballistic arc against the
    /// terrain heightfield and raises its aim point only as far as the
    /// lowest target height whose round clears the ground, and leads the
    /// locked target by its velocity relative to the halved launcher
    /// velocity inherited by cannon rounds; when false every cannon code
    /// path is bit-identical to stock. Not part of the sim digest - it is
    /// setup configuration every peer resolves identically before tick 0.
    pub enhanced_cannon: bool,
    /// Host gameplay enhancement installed once at mission setup
    /// (`[enhancements] enhanced_hellfires` in the host config file, or the
    /// lobby START modifiers in multiplayer). When true player launches from
    /// the normal Hellfire slot use the retail GPS/Sidewinder fire-and-forget
    /// guidance law while preserving the Hellfire lane, ordering, capacity,
    /// and HUD label. No fixed ten-round cheat grant is created. Not part of
    /// the sim digest - it is setup configuration every peer resolves
    /// identically before tick 0.
    pub enhanced_hellfires: bool,
    /// Optional per-group gameplay tuning (health / targeting distance /
    /// finite ammo / weapon-category toggles) installed once before tick 0
    /// from the host `[tuning]` config section or the lobby START
    /// modifiers. `GameplayTuning::stock()` - the default - skips every
    /// scaling branch so oracle behavior stays byte-identical. A non-stock
    /// profile is mixed into the sim digest so peers that resolved
    /// different profiles flag a desync instead of silently diverging.
    pub tuning: GameplayTuning,
    /// Theater used to select the byte-different CMAH/CMBH/CMCH hardpoint
    /// attachment records. The geometry differs by one authored unit in the
    /// depth component, so spawn math carries the selector rather than
    /// approximating a single theater-neutral value.
    pub player_theater: Theater,
    /// Guided-missile per-object state keyed by arena index. The oracle
    /// spreads these across dedicated parallel arrays (initial/half range,
    /// loft bias, desired attitudes); the independent representation keeps
    /// them out of the flat object struct.
    missile_states: std::collections::HashMap<u32, MissileState>,
    /// Launcher-side linked guided missile slot (`DAT_0049ed80` analogue),
    /// keyed by launcher object slot. Every guided launch clobbers the
    /// launcher's link; missile death clears it when still current.
    launcher_missile_links: std::collections::HashMap<u32, u32>,
    /// Parallel-array residue for a retired guided missile: kill-self does
    /// not touch the oracle guidance lanes (`0048ad80` own-target,
    /// `00486d80` loft tier, ...), so a dead slot still shows its last
    /// values until a new constructor claims it. Keyed by arena index with
    /// the object generation recorded at retire - a reclaimed slot's bumped
    /// generation invalidates the stale entry. Export-only residue; never
    /// read back into simulation state and outside `digest`.
    retired_missile_states: std::collections::HashMap<u32, (u32, MissileState)>,
    /// Enhanced-rocket (`Sim::enhanced_rockets`) launch locks: the exact
    /// target `ObjectId` - arena index AND generation - captured from the
    /// firing lane's `current_target` at rocket construction, keyed by the
    /// rocket's own (arena index, generation). The generation is what makes
    /// the lock specific: a reclaimed target slot bumps its generation and
    /// the stale entry simply stops resolving, so the rocket continues
    /// ballistically and never reacquires. Empty in stock mode, so every
    /// stock rocket path is bit-identical.
    rocket_guidance: std::collections::HashMap<u64, ObjectId>,
    /// Owner-link object slot for ordnance and damaging effect objects keyed
    /// by (arena index, generation). Guided weapons already carry this link in
    /// `MissileState`; bullets, rockets, and explosion objects use this table.
    ordnance_owners: std::collections::HashMap<u64, u32>,
    /// Optional per-projectile air/ground direct-hit payloads keyed by
    /// (arena index, generation). Only player ground weapons use the lane;
    /// oracle stock ordnance has no entry and keeps its constructor payload.
    ordnance_payloads: std::collections::HashMap<u64, crate::vehicle::GroundWeaponDamage>,
    /// Persistent positional object-loop bindings keyed by
    /// (arena index, generation). This is presentation-facing oracle object
    /// state; like pending presentation effects it is deterministic host
    /// output rather than multiplayer input and is therefore outside `digest`.
    object_sound_loops: std::collections::HashMap<u64, ObjectSoundLoop>,
    /// Positional direct-fire one-shots emitted by weapon constructors.
    positional_sound_events: Vec<PositionalSoundEvent>,
    /// Kill reports emitted at oracle kill bookkeeping, awaiting host drain.
    /// Presentation-only: outside the digest, exactly like sound events.
    kill_events: Vec<KillEvent>,
    /// Temporary diagnostic: explosion-sound push counts keyed by emitter
    /// site. Removed once the artillery-loop divergence is resolved.
    pub debug_explosion_site_counts: std::collections::BTreeMap<&'static str, usize>,
    /// Non-positional direct mixer-voice constructor reports awaiting host
    /// sample decoding, allocation, and per-voice queue playback.
    direct_voice_events: Vec<DirectVoiceEvent>,
    /// Oracle `0044fba8` x-sorted neighbor table: `(x key dword, object slot)`
    /// pairs rebuilt only when the pre-increment mission tick is a multiple of
    /// sixteen, so entries can be up to fifteen ticks stale. Slot order is the
    /// builder's insertion order; the sort is stable for equal x keys.
    neighbor_xsort_entries: Vec<(u32, u32)>,
    /// Oracle `DAT_0044dba8` per-slot one-based rank seeds written by the same
    /// builder. The builder zeroes every seed before assigning ranks, so a
    /// slot without a collidable entry scans from seed zero.
    neighbor_xsort_ranks: std::collections::HashMap<u32, u32>,
    /// Ground-vehicle route/turret/chassis state keyed by
    /// (arena index, generation).
    ground_ai: std::collections::HashMap<u64, GroundAiState>,
    /// Player-only manual-turret trim/lock state for ground vehicles,
    /// keyed by (arena index, generation). Empty in every aircraft-only
    /// session, so the digest schema below can gate on emptiness without
    /// disturbing stock hashes.
    player_ground: std::collections::HashMap<u64, PlayerGroundState>,
    /// NPC helicopter route/combat/control-byte state keyed by
    /// (arena index, generation).
    helicopter_ai: std::collections::HashMap<u64, AircraftAiState>,
    /// Type-template/destruction state keyed by (arena index, generation).
    /// Only mission-placed objects need explicit registrations; unregistered
    /// destructibles receive a behavior-derived generic family lazily.
    destruction: std::collections::HashMap<u64, DestructionState>,
    /// Object keys whose post-death phase verb already ran at the object's
    /// own position inside the ascending object scan this tick (oracle
    /// `sim_frame_step` invokes each slot's behavior vector in place). The
    /// post-scan `process_destruction` pass skips them so their master-RNG
    /// draws bind to oracle stream positions exactly once.
    scan_processed_destruction: std::collections::HashSet<u64>,
    /// Oracle `DAT_00492d80` lane residue for objects that do not own it.
    /// The BOOM-family effect body uses the lane as its flipbook frame
    /// index; the lane keeps its last written value after the object dies
    /// or the slot is reused by a non-writing object, so the map is keyed
    /// by arena index alone and never cleared.
    effect_frame_lane: std::collections::BTreeMap<u32, i32>,
    /// Effect-verb dispatch lane keyed by arena index: the oracle binds a
    /// verb pointer per object at construction, which Rust models as the
    /// `EFFECT_ROLE_*` tag. Constructors whose oracle form leaves the
    /// 00488d80 spin lane unwritten must keep residue in `rotor` for the
    /// yaw_rate export, so the role lives here instead.
    effect_role_lane: std::collections::BTreeMap<u32, i64>,
    /// Oracle `DAT_0049cd80` countdown for FIRE residue objects: randomized
    /// remaining life `(rng & 0xff) + 0xf0`, decremented by four per open
    /// tick by verb `004a9dfe`. Separate from the exported velocity lanes -
    /// the oracle keeps the value in an unexported cell.
    fire_life_lane: std::collections::BTreeMap<u32, i64>,
    /// Scatter children produced by PUFF/CPUF emitter verbs that ran at
    /// their interleave point inside the batched aircraft phase. The
    /// deferred spawn channel drains them alongside in-scan smoke spawns.
    pending_puff_spawns: Vec<(u32, crate::object::Object)>,
    /// Once-per-object oracle kill bookkeeping by mission unit. This feeds
    /// trigger kill counting and the objective lanes.
    kill_counts: std::collections::HashMap<u32, u32>,
    /// Pending fatal attacker/owner slot keyed by victim object identity. The
    /// oracle's central damage body updates its victim-indexed owner lane at
    /// the fatal hit even when destruction bookkeeping is delayed by a
    /// structure countdown.
    fatal_damage_sources: std::collections::HashMap<u64, i64>,
    /// Oracle adaptive-music scan timers (`DAT_00460d34` combat and
    /// `DAT_00460d38` alert). They are written by exact threat-scan paths and
    /// decremented once per simulation tick after the object phase.
    music_scan_timers: cg_mission::MusicScanTimers,
    /// Oracle adaptive-music player-kill latch (`DAT_00462c19`). The central
    /// damage body sets it when the local player object is the fatal attacker;
    /// the host music machine clears it when a flight/alert transition
    /// consumes the little-win insert.
    music_player_kill_latch: bool,
    /// Mutable oracle objective lanes (`DAT_00460b34` analogue), indexed by
    /// mission unit. Positive values are remaining objective counts; mission
    /// setup installs the compiled initial census here.
    objective_lanes: [i32; 64],
    /// Total initial objective count (`DAT_00460b30` analogue).
    objective_initial_total: i32,
    /// Remaining global objective count (`DAT_00460b28` analogue).
    objective_remaining: i32,
    /// Oracle per-player kill statistics. Index 0 is the local single-player
    /// pilot slot in this host's object layout.
    player_kill_stats: [PlayerKillStats; 10],
    /// Oracle replay control-record latch - the per-object record
    /// (`DAT_0046ed80 + object*8`) the lockstep copier merges one input
    /// generation into every 12 sim ticks. Present only during `.REC`
    /// cadence replay. Bytes 0..3 are the persistent axes/collective, byte 4
    /// accumulates fire/scan event counts (transferred into the sim
    /// accumulators at merge time), byte 5 accumulates waypoint/special
    /// bits, byte 6 low bits are actuator pulses consumed as one-tick
    /// triggers, byte 7 carries weapon class, targeting modes, and the
    /// 0x10/0x20 one-shots cleared on consumption.
    pub oracle_control_record: Option<crate::replay::OracleControlFrame>,
    /// Byte-6 low bits the control consumers have already seen. The lane
    /// retains bits the oracle keeps (rotor-enable `0x02` survives for the
    /// whole sortie), but the actuator consumers treated each bit as a
    /// single start pulse - without this mask the persistent lane bit
    /// would re-arm `rotor_moving` every from-latch tick and oscillate the
    /// rail at its endpoint (c1m4 evidence: oracle rail parks at
    /// 0x40000000, an unmasked consumer hovers ~3 steps below it). A merge
    /// clears delivered bits the new generation re-writes.
    control_pulses_delivered: u8,
    /// Byte 3 of the leader object's packed control record as visible to
    /// WING's startup gate (`cmp cl,[leader*8+0x46ed83]` at 0045c087).
    /// Semantic input keeps only the zero/nonzero lever fact here; replay
    /// uses the packed byte verbatim. This is deliberately not the
    /// post-processed effective collective `DAT_004aa370`.
    leader_collective_control_byte: u8,
    /// Multiplayer player lanes for every active player slot in server
    /// slot order. Empty in single-player/replay - `self`'s per-player
    /// fields are the lane then. In multiplayer runs every entry is
    /// authoritative for its slot; the active lane is swapped into `self`
    /// during that slot's turn and `self.player` stays the local camera/HUD
    /// object between ticks.
    pub player_slots: Vec<PlayerSlotState>,
    /// Index into `player_slots` of the local pilot's lane - the slot whose
    /// state lives in `self`'s per-player fields for HUD/presentation reads.
    pub local_player_slot: u32,
    /// Oracle STARTPOS table (`DAT_00438374`) resolved to player spawn
    /// poses, installed by the mission host before multiplayer play. The
    /// multiplayer respawn primitive `00437eac` picks among these; the
    /// list is immutable mission configuration, identical on every
    /// multiplayer peer, and intentionally outside the digest like the other
    /// host-installed world services.
    pub mp_respawn_points: Vec<MpRespawnPoint>,
    /// Per-slot lane snapshot captured by `init_player_slots`: the clean
    /// post-setup lane (loadout stores, targeting defaults, rail state)
    /// that `mp_respawn_player` restores into a dead slot. Immutable
    /// configuration derived deterministically from setup, so it stays
    /// outside the digest.
    player_slot_spawn_lanes: Vec<PlayerSlotState>,
    /// Per-slot object flags captured at `init_player_slots` - the live
    /// low flags byte (active/collidable/air/priority/team lanes) that
    /// `mp_respawn_player` restores when no destruction registration is
    /// available to supply the type flags.
    player_slot_spawn_flags: Vec<u32>,
    /// Per-tick landing-support cue output indexed by multiplayer lane.
    /// This is presentation output only: the authoritative centring motion
    /// is already part of collision behavior, while this lane-resolved copy
    /// lets a server project each pilot's HUD cue without guessing which
    /// subject produced the single-player workspace scalar.
    player_landing_cues: Vec<Option<LandingCue>>,
    /// Per-tick FARP service pulse output indexed by multiplayer lane.
    /// The pulse is consume-once presentation output and intentionally
    /// outside the digest; weapon-store changes remain the authoritative
    /// simulation effect.
    player_rearm_service_pulses: Vec<bool>,
}

/// Deterministic lobby modifiers locked into `START` and applied inside
/// the simulation (multiplayer-state spec §Phase 2). Every peer installs
/// the same values from `StartInfo.modifiers`, so the scaled damage and
/// infinite-ammo paths stay bit-identical across multiplayer peers. `Default`
/// is unmodified oracle behavior.
#[derive(Debug, Clone)]
pub struct SimModifiers {
    /// Hull-damage multiplier applied to player-lane objects
    /// (`is_player_slot`). Applies to weapon hits and collision pulses,
    /// not to the categorical kill verbs.
    pub player_damage_scale: f64,
    /// Hull-damage multiplier applied to every non-player object.
    pub enemy_damage_scale: f64,
    /// Player weapon stores never decrement.
    pub infinite_ammo: bool,
    /// Player-lane hull is inert to damage pulses.
    pub invulnerable_players: bool,
}

impl Default for SimModifiers {
    fn default() -> Self {
        SimModifiers {
            player_damage_scale: 1.0,
            enemy_damage_scale: 1.0,
            infinite_ammo: false,
            invulnerable_players: false,
        }
    }
}

impl Sim {
    pub fn new() -> Self {
        let weapons = WeaponStores::default();
        let selected_weapon = weapons.oracle_initial_selection();
        Sim {
            objects: ObjectArena::new(),
            tick: 0,
            player: None,
            triggers: None,
            flight: None,
            terrain_avoidance_height: None,
            ground_contact_height: None,
            counter_baseline: 0,
            pending_effects: Vec::new(),
            mission_state: 0,
            mission_ended: false,
            player_waypoints: Vec::new(),
            npc_waypoints: Vec::new(),
            highest_waypoint: 0,
            active_waypoint: 0,
            waypoint_capture_radius: WAYPOINT_CAPTURE_RANGE,
            position_table: cg_mission::OraclePositionTable::new(),
            waypoint_latches: [0; POSITION_TABLE_ENTRIES],
            initial_group_population: std::collections::HashMap::new(),
            group_population_captured: false,
            wind_segments: Vec::new(),
            wind: cg_mission::WindState::default(),
            active_player_count: 1,
            collisions_enabled: true,
            player_vehicle: crate::vehicle::VehicleProfile::COMANCHE,
            player_platform: crate::vehicle::PlayerPlatform::COMANCHE,
            weapons,
            weapon_capacity: weapons,
            rearm_service_pulse: false,
            landing_cue: None,
            deferred_case_d_collisions: Vec::new(),
            replay_command: None,
            unsupported_replay_command: None,
            wingman_objects: Vec::new(),
            wingman_command_mailbox: 0,
            // Oracle mission initialization stores DAT_0042e1b8 = 1 and
            // clears only the posting mailbox DAT_0042e1bc.
            last_wingman_command: 1,
            wingman_handoff_target: -1,
            wingman_behavior_command: None,
            wingman_command_goal: (0, 0),
            wingman_base_goal: (0, 0),
            wingman_event_mailbox: WingmanEventMailbox::new(),
            selected_weapon,
            current_target: None,
            previous_target: None,
            tm_memory_mode: false,
            // Retail live play starts in TM priority mode. The packed input
            // byte can still clear/toggle this state through O/Q/P exactly
            // as decoded; this is only the initial live-input state.
            tm_priority_mode: true,
            tm_memory_scan_pending: false,
            queued_target_scans: 0,
            queued_waypoint_cycles: 0,
            target_memory: TargetMemory::new(),
            owner_target_tracking: OwnerTargetTracking::default(),
            paint_timers: PaintTimers::new(),
            unit_scan_state: [0; 64],
            relational_bits: [0; 64],
            unit_attacked: [0; 64],
            fire_quanta: 0,
            cannon_signature_timer: 0,
            signature_suppression_countdown: 0,
            signature_suppression_pending: false,
            universe_freeze_countdown: 0,
            universe_freeze_pending: false,
            stores_rail: 0,
            rail_animating: false,
            rail_reversing: false,
            pending_hardpoint: None,
            hardpoint_counter: 0,
            radio_message_countdown: 0,
            instructor_mixer_voice_active: false,
            copilot_byte: 0,
            efams: false,
            mission_efams: false,
            enhanced_rockets: false,
            enhanced_cannon: false,
            enhanced_hellfires: false,
            tuning: GameplayTuning::stock(),
            player_theater: Theater::Green,
            missile_states: std::collections::HashMap::new(),
            launcher_missile_links: std::collections::HashMap::new(),
            retired_missile_states: std::collections::HashMap::new(),
            rocket_guidance: std::collections::HashMap::new(),
            ordnance_owners: std::collections::HashMap::new(),
            ordnance_payloads: std::collections::HashMap::new(),
            object_sound_loops: std::collections::HashMap::new(),
            positional_sound_events: Vec::new(),
            kill_events: Vec::new(),
            debug_explosion_site_counts: std::collections::BTreeMap::new(),
            direct_voice_events: Vec::new(),
            neighbor_xsort_entries: Vec::new(),
            neighbor_xsort_ranks: std::collections::HashMap::new(),
            ground_ai: std::collections::HashMap::new(),
            player_ground: std::collections::HashMap::new(),
            helicopter_ai: std::collections::HashMap::new(),
            destruction: std::collections::HashMap::new(),
            scan_processed_destruction: std::collections::HashSet::new(),
            effect_frame_lane: std::collections::BTreeMap::new(),
            effect_role_lane: std::collections::BTreeMap::new(),
            fire_life_lane: std::collections::BTreeMap::new(),
            pending_puff_spawns: Vec::new(),
            kill_counts: std::collections::HashMap::new(),
            fatal_damage_sources: std::collections::HashMap::new(),
            music_scan_timers: cg_mission::MusicScanTimers::default(),
            music_player_kill_latch: false,
            objective_lanes: [0; 64],
            objective_initial_total: 0,
            objective_remaining: 0,
            player_kill_stats: [PlayerKillStats::default(); 10],
            oracle_control_record: None,
            control_pulses_delivered: 0,
            leader_collective_control_byte: 0,
            player_slots: Vec::new(),
            local_player_slot: 0,
            mp_respawn_points: Vec::new(),
            player_slot_spawn_lanes: Vec::new(),
            player_slot_spawn_flags: Vec::new(),
            player_landing_cues: Vec::new(),
            player_rearm_service_pulses: Vec::new(),
            modifiers: SimModifiers::default(),
        }
    }

    /// Merge one `.REC` input generation into the oracle control-record
    /// latch with the byte-exact lockstep copier semantics:
    ///
    /// ```text
    /// record[0..3]  = frame[0..3]            ; axes+collective copied
    /// record[4]    += frame[4]               ; fire/scan counts accumulate
    /// record[5]     = (record[5] & 0xe0) + frame[5]
    /// record[6]     = (record[6] & 0x07) | frame[6]
    /// record[7]     = frame[7]
    /// ```
    ///
    /// The merged record persists across the generation's 12 sim ticks;
    /// consumers mutate it per tick (actuator pulses and the byte-7
    /// 0x10/0x20 one-shots are cleared after their first consuming tick).
    /// Fire/scan event counts transfer into the sim's persistent quantum
    /// accumulators exactly once here - the per-tick path must never
    /// re-apply them. Special-command packets are likewise consumed once at
    /// the boundary. Returns the special command for host reporting when
    /// the frame is one.
    /// Oracle player-construction control-latch seed. The PLYR secondary
    /// hook (`00437d6a`) ORs the rotor-enable bit (`0x02`) into the
    /// controlled object's `DAT_0046ed86` control byte at construction;
    /// the lane is persistent latch state that every later generation
    /// merge preserves through its `& 0x07` low-bit keep. Replay drivers
    /// install it before the first merge/export so the record shows the
    /// constructor state the oracle holds at RECL activation.
    pub fn install_oracle_control_latch_seed(&mut self) {
        let record = self.oracle_control_record.get_or_insert_default();
        record.request_rotor_pulse();
        // The PLYR hook's rotor-enable write was consumed at construction;
        // it must not re-arm the actuator on every from-latch tick.
        self.control_pulses_delivered |= 2;
    }

    /// Return control ownership to the live semantic input path after replay
    /// takeover's final input-ring frame has been applied. The packed lane is
    /// replay-only in this host split; leaving it installed would mask every
    /// later semantic input because the latch is persistent by design.
    pub fn clear_oracle_control_latch(&mut self) {
        self.oracle_control_record = None;
        self.control_pulses_delivered = 0;
    }

    pub fn merge_oracle_control_frame(
        &mut self,
        frame: &crate::replay::OracleControlFrame,
    ) -> Option<crate::replay::OracleSpecialCommand> {
        // Lazily created records carry the PLYR-hook constructor seed so
        // pump-driven replay paths converge on the same lane bytes.
        let record = self
            .oracle_control_record
            .get_or_insert_with(|| {
                crate::replay::OracleControlFrame::new([0, 0, 0, 0, 0, 0, 2, 0])
            });
        record.merge_control_frame(frame);
        // Low bits the new generation re-writes are fresh pulses - clear
        // their delivered marks so each re-arms its actuator once.
        self.control_pulses_delivered &= !(frame.bytes[6] & 7);
        // Event-count transfer (00451298): the oracle adds byte 4 into the
        // record where the weapon/targeting consumers drain the nibbles in
        // place - the record IS the quanta queue. The sim's fire_quanta and
        // queued_target_scans are those same consumer-visible accumulators,
        // so the counts move once here and the exported lane is re-derived
        // from them. The cross-nibble carry of the oracle's single-byte add
        // is not reproduced; generation counts never approach 16 in practice.
        self.fire_quanta = (self.fire_quanta + frame.fire_quanta()) & 15;
        self.queued_target_scans = (self.queued_target_scans + frame.target_scan_quanta()).min(15);
        self.sync_oracle_control_record_quanta();
        let command = frame.special_command();
        if let Some(command) = command {
            self.replay_command = Some(command);
            if command.tag == crate::replay::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET {
                if let Some(player) = self.player.and_then(|id| self.objects.get_mut(id)) {
                    player.dynamics.external_altitude_target = command.parameter as i32;
                }
            } else if command.tag == crate::replay::OracleControlFrame::COMMAND_WINGMAN_ORDER {
                self.post_wingman_order(command.parameter);
            } else if command.tag == crate::replay::OracleControlFrame::COMMAND_SIGNATURE_SUPPRESSION {
                self.signature_suppression_pending = true;
            } else if command.tag == crate::replay::OracleControlFrame::COMMAND_END_MISSION {
                self.note_end_mission_command();
            } else {
                self.unsupported_replay_command = Some(command);
            }
        }
        command
    }

    /// Packed command 0x0f (END_MISSION / playback-debrief end): the oracle's
    /// caseD mode-0xf branch runs `FUN_004b76e0` end-of-mission sequencing
    /// and latches `DAT_004b3ba0 = 2`, after which the `LAB_004aabb4` ended
    /// block consumes one master-stream draw per object tick. The same
    /// branch clears the command bits of the object's packed-control byte
    /// (`DAT_0046ed85 &= 0xe0`); mirror that on the merged record so later
    /// latch ticks do not re-read the command nibble.
    fn note_end_mission_command(&mut self) {
        self.mission_ended = true;
        if let Some(record) = self.oracle_control_record.as_mut() {
            record.retain_waypoint_cycle_bits();
        }
    }

    /// Packed-command-tag-4 cheat effect. caseD's dispatcher writes
    /// DAT_00449b34 inside the object pass, so use the same deferred boundary
    /// as signature suppression: this input quantum cannot be consumed by the
    /// object-entry gate that has already run for the current frame.
    pub fn request_universe_freeze(&mut self) {
        self.universe_freeze_pending = true;
    }

    /// Packed-command-tag-5 cheat effect. This uses the same deferred write
    /// boundary as the control packet so a four-tick decay quantum cannot
    /// consume the freshly written 900 count early.
    pub fn request_signature_suppression(&mut self) {
        self.signature_suppression_pending = true;
    }

    /// Host-only convenience with no oracle counterpart: cancel an active
    /// freeze-time lane immediately. The oracle cheat is a one-way 0xe10
    /// write with no off edge at all; menu-driven toggling needs one.
    /// Deterministic - the zeroing lands at the same input boundary as the
    /// request path.
    pub fn cancel_universe_freeze(&mut self) {
        self.universe_freeze_countdown = 0;
        self.universe_freeze_pending = false;
    }

    /// Host-only companion to `cancel_universe_freeze` for the signature
    /// suppression lane.
    pub fn cancel_signature_suppression(&mut self) {
        self.signature_suppression_countdown = 0;
        self.signature_suppression_pending = false;
    }

    /// Test/telemetry access to the oracle freeze-time lane - a binary
    /// state in this engine (oracle decay deliberately removed), holding
    /// either zero or the oracle activation value.
    pub fn universe_freeze_countdown(&self) -> u32 {
        self.universe_freeze_countdown
    }

    /// Test/telemetry access to the signature-suppression lane - likewise
    /// a binary state in this engine.
    pub fn signature_suppression_countdown(&self) -> u32 {
        self.signature_suppression_countdown
    }

    /// Whether the oracle `DAT_004b3ba0 == 2` end-of-mission latch has
    /// run (trigger END or packed control command 0x0f). Host code maps
    /// this to `MissionEndKind::End` so a remote pilot's end command
    /// opens the debrief identically on every peer.
    pub fn mission_ended(&self) -> bool {
        self.mission_ended
    }

    /// Latch the end-of-mission sequencing bit without implying either a
    /// win or loss trigger. Server-owned multiplayer death policies use this
    /// when their rules make the mission terminal for every lane.
    pub fn force_mission_end(&mut self) {
        self.mission_ended = true;
    }

    /// Scale one hull-damage payload destined for the object at
    /// `target_index` under the installed lobby modifiers. Player-lane
    /// objects use `player_damage_scale` - or zero when
    /// `invulnerable_players` - and everything else uses
    /// `enemy_damage_scale`. The `f64` multiply-then-round is IEEE-754
    /// exact, so all peers compute the same integer pulse.
    pub fn modified_hull_damage(&self, target_index: u32, payload: i64) -> i64 {
        let scale = if self.is_player_slot(target_index) {
            if self.modifiers.invulnerable_players {
                return 0;
            }
            self.modifiers.player_damage_scale
        } else {
            self.modifiers.enemy_damage_scale
        };
        (payload as f64 * scale).round() as i64
    }

    /// Whether player weapon stores are frozen by the `infinite_ammo`
    /// lobby modifier. Store-consumption sites gate on this rather than
    /// reading `modifiers` directly so the semantic stays in one place.
    pub fn infinite_ammo(&self) -> bool {
        self.modifiers.infinite_ammo
    }

    /// Register an object as a WING-mailbox consumer and apply the oracle
    /// spawn hook's base-destination copy (`DAT_0042e1a8/ac`). Duplicate
    /// registration is ignored.
    pub fn register_wingman_object(&mut self, id: ObjectId) {
        let object = self.objects.get(id);
        let valid = object.is_some_and(|object| object.has_live_flags_byte() && object.behavior == crate::object::Behavior::FixedWing);
        if valid && !self.wingman_objects.contains(&id) {
            if let Some(object) = object {
                self.wingman_base_goal = (object.x, object.z);
            }
            self.wingman_objects.push(id);
        }
    }

    /// Post packed control command 0x0c's parameter to DAT_00449b3c. The
    /// packet itself is instantaneous; conversion into consume-once trigger
    /// state happens only in a registered WING object's decision pass.
    pub fn post_wingman_order(&mut self, parameter: u32) {
        self.wingman_command_mailbox = parameter;
    }

    /// Most recently initialized valid wingman object - the oracle's
    /// DAT_0042e1cc lane. Earlier registered wingmen remain formation actors,
    /// but orders-menu state and handoff acceptance test this newest slot.
    fn operative_wingman_id(&self) -> Option<ObjectId> {
        self.wingman_objects.last().copied()
    }

    /// Number of wingman spawn objects successfully initialized/registered.
    /// Single-player loading replaces the mission-header availability count
    /// with this value in the oracle.
    pub fn registered_wingman_count(&self) -> i64 {
        self.wingman_objects.len() as i64
    }

    /// Whether one object-table slot is a registered WING-mailbox consumer.
    /// Public for read-only observer telemetry (moving-map pen
    /// classification); callers must not use it to mutate simulation state.
    pub fn is_wingman_object(&self, index: u32, generation: u32) -> bool {
        self.wingman_objects
            .iter()
            .any(|id| id.index == index && id.generation == generation)
    }

    /// Live team-mate state backing FONTMGR variable KA.
    pub fn wingman_team_state(&self) -> WingmanTeamState {
        let Some(id) = self.operative_wingman_id() else {
            return WingmanTeamState::Unavailable;
        };
        let alive = self.objects.get(id).is_some_and(|object| object.hull > 0);
        if alive { WingmanTeamState::Active } else { WingmanTeamState::Down }
    }

    /// Oracle DAT_0042e1b8 persistent order dword. Mission initial state is
    /// order 1, Follow and Engage.
    pub fn last_wingman_order(&self) -> u32 {
        self.last_wingman_command
    }

    /// Oracle DAT_004a7d80 global handoff slot; negative when no handoff is
    /// armed. The value is intentionally exposed rather than translated so
    /// HUD state and tests can reproduce the oracle's exact sign tests.
    pub fn wingman_handoff_target_slot(&self) -> i64 {
        self.wingman_handoff_target
    }

    /// WING mailbox front-end decoded at 0047a7c6..0047a863: objects are
    /// scanned in registration/table order, each object's decision gate is
    /// its index modulo 16, and exactly one consumer clears the posted order.
    /// Acceptance stamps both the last-command dword and the consume-once
    /// trigger event dword.
    fn service_wingman_mailbox(&mut self) {
        let posted = self.wingman_command_mailbox;
        if posted == 0 {
            return;
        }
        let mut accepted = None;
        for id in self.wingman_objects.iter().copied() {
            // The behavior-phase cadence cell is mission_tick + 1 XOR the
            // object index. A low-nibble decision quantum therefore occurs
            // when (tick + 1) and the index have the same low nibble.
            if (self.tick + 1) & 15 != i64::from(id.index) & 15 {
                continue;
            }
            let valid = self
                .objects
                .get(id)
                .is_some_and(|object| object.has_live_flags_byte() && object.behavior == crate::object::Behavior::FixedWing);
            if valid {
                accepted = Some(id);
                break;
            }
        }
        if let Some(id) = accepted {
            self.wingman_command_mailbox = 0;
            self.last_wingman_command = posted;
            self.wingman_behavior_command = Some((id, posted));
            self.wingman_event_mailbox.post(posted);
        }
    }

    /// Stable digest of all multiplayer-visible simulation state. Static asset
    /// bytes and host service closures are excluded, but mutable object,
    /// trigger, weapon, targeting, ordnance, vehicle-AI, destruction, wind,
    /// waypoint, and mission-control state is included. HashMap keys are
    /// sorted before hashing, so the result does not depend on iteration or
    /// process randomization.
    pub fn digest(&self) -> u64 {
        fn mix(hash: &mut u64, byte: u8) {
            *hash ^= u64::from(byte);
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        fn mix_u64(hash: &mut u64, value: u64) {
            for byte in value.to_le_bytes() {
                mix(hash, byte);
            }
        }
        fn mix_i64(hash: &mut u64, value: i64) {
            mix_u64(hash, value as u64);
        }
        fn mix_bool(hash: &mut u64, value: bool) {
            mix(hash, u8::from(value));
        }
        fn mix_object_id(hash: &mut u64, id: Option<ObjectId>) {
            match id {
                Some(id) => {
                    mix(hash, 1);
                    mix_u64(hash, u64::from(id.index));
                    mix_u64(hash, u64::from(id.generation));
                }
                None => mix(hash, 0),
            }
        }
        fn mix_weapon_slot(hash: &mut u64, slot: Option<WeaponSlot>) {
            match slot {
                Some(slot) => {
                    mix(hash, 1);
                    mix_u64(hash, slot.index() as u64);
                }
                None => mix(hash, 0),
            }
        }
        fn mix_weapon_stores(hash: &mut u64, stores: WeaponStores) {
            for value in [
                stores.cannon,
                stores.rockets,
                stores.stingers,
                stores.hellfires,
                stores.artillery,
                stores.wingmen,
                stores.sidewinders,
                stores.coax,
            ] {
                mix_i64(hash, value);
            }
        }
        fn move_family_code(family: cg_mission::MoveFamily) -> u8 {
            match family {
                cg_mission::MoveFamily::Aircraft => 0,
                cg_mission::MoveFamily::GroundVehicle => 1,
                cg_mission::MoveFamily::Coll => 2,
                cg_mission::MoveFamily::Bust => 3,
                cg_mission::MoveFamily::Towr => 4,
                cg_mission::MoveFamily::Fall => 5,
                cg_mission::MoveFamily::Toss => 6,
                cg_mission::MoveFamily::Null => 7,
                cg_mission::MoveFamily::Fuel => 8,
                cg_mission::MoveFamily::Funs => 9,
                cg_mission::MoveFamily::Drop => 10,
                cg_mission::MoveFamily::Other => 11,
            }
        }
        fn death_phase_code(phase: DeathPhase) -> u8 {
            match phase {
                DeathPhase::Live => 0,
                DeathPhase::GroundTimer => 1,
                DeathPhase::VehicleTransition => 2,
                DeathPhase::FallingWreck => 3,
                DeathPhase::SinkingWreck => 4,
                DeathPhase::PersistentWreck => 5,
                DeathPhase::BustCountdown => 6,
                DeathPhase::CollCountdown => 7,
                DeathPhase::CollSinking => 8,
                DeathPhase::TowerCountdown => 9,
                DeathPhase::TowerTopple => 10,
                DeathPhase::FunsCountdown => 11,
                DeathPhase::FuelCountdown => 12,
                DeathPhase::TipsCountdown => 13,
                DeathPhase::TipsTopple => 14,
                DeathPhase::DropFalling => 15,
                DeathPhase::DropLanded => 16,
                DeathPhase::DropSinking => 17,
            }
        }
        fn structure_move_code(verb: StructureMoveVerb) -> u8 {
            match verb {
                StructureMoveVerb::None => 0,
                StructureMoveVerb::Fuel => 1,
                StructureMoveVerb::Tips => 2,
                StructureMoveVerb::Funs => 3,
                StructureMoveVerb::Towr => 4,
                StructureMoveVerb::Bust => 5,
                StructureMoveVerb::Coll => 6,
                StructureMoveVerb::Null => 7,
                StructureMoveVerb::Puff => 8,
                StructureMoveVerb::Cpuf => 9,
                StructureMoveVerb::Loco => 10,
            }
        }
        fn ground_move_code(verb: GroundMoveVerb) -> u8 {
            match verb {
                GroundMoveVerb::Trck => 0,
                GroundMoveVerb::Trac => 1,
                GroundMoveVerb::Wtnk => 2,
                GroundMoveVerb::Tgun => 3,
                GroundMoveVerb::Wgun => 4,
                GroundMoveVerb::Wmsl => 5,
                GroundMoveVerb::Tank => 6,
                GroundMoveVerb::Tnk2 => 7,
                GroundMoveVerb::Gun1 => 8,
                GroundMoveVerb::Gun2 => 9,
                GroundMoveVerb::Gun3 => 10,
                GroundMoveVerb::Gun4 => 11,
                GroundMoveVerb::Nanu => 12,
                GroundMoveVerb::Shal => 13,
                GroundMoveVerb::Lcac => 14,
            }
        }
        fn mix_collision(hash: &mut u64, collision: CollisionProfile) {
            for value in [collision.coarse_radius, collision.horizontal_radius, collision.lower_extent, collision.upper_extent] {
                mix_i64(hash, value);
            }
        }

        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        // A non-stock gameplay-tuning profile is setup configuration every
        // peer resolved from the same START modifiers; mixing it makes a
        // peer that silently fell back to stock digest-visible. Stock
        // mixes nothing, keeping the pinned digest schema unchanged.
        if !self.tuning.is_stock() {
            for side in TuningSide::ALL {
                let group = self.tuning.group(side);
                for value in [
                    group.health_percent,
                    group.range_percent,
                    group.ammo_percent,
                ] {
                    mix_u64(&mut hash, u64::from(value));
                }
                mix_u64(&mut hash, u64::from(group.disabled_weapons));
            }
            mix_u64(&mut hash, u64::from(self.tuning.enemy_count_percent));
        }
        // Per-player lane view for the multiplayer digest. In multiplayer every
        // slot's lane is hashed in slot order so all peers produce the same
        // value regardless of which slot is their local workspace - hashing
        // `self.player` or the workspace fields directly would leak
        // peer-local identity. Single-player and replay runs hash the one
        // workspace lane, producing exactly the same byte stream as before.
        let lane_fallback;
        let lanes: &[PlayerSlotState] = if self.player_slots.is_empty() {
            lane_fallback = vec![self.capture_player_lane()];
            &lane_fallback
        } else {
            &self.player_slots
        };
        mix_u64(&mut hash, self.objects.digest());
        mix_i64(&mut hash, self.tick);
        for lane in lanes {
            mix_object_id(&mut hash, lane.object);
        }
        match self.triggers.as_ref() {
            Some(triggers) => {
                mix(&mut hash, 1);
                mix_u64(&mut hash, triggers.digest());
            }
            None => mix(&mut hash, 0),
        }
        mix_i64(&mut hash, self.counter_baseline);
        mix_i64(&mut hash, i64::from(self.mission_state));
        mix_bool(&mut hash, self.mission_ended);
        mix_u64(&mut hash, self.player_waypoints.len() as u64);
        for &(x, z) in &self.player_waypoints {
            mix_i64(&mut hash, x);
            mix_i64(&mut hash, z);
        }
        mix_u64(&mut hash, self.npc_waypoints.len() as u64);
        for (group, waypoints) in &self.npc_waypoints {
            mix(&mut hash, *group);
            mix_u64(&mut hash, waypoints.len() as u64);
            for &(x, z) in waypoints {
                mix_i64(&mut hash, x);
                mix_i64(&mut hash, z);
            }
        }
        mix_u64(&mut hash, self.highest_waypoint as u64);
        for lane in lanes {
            mix_u64(&mut hash, lane.active_waypoint as u64);
        }
        mix_i64(&mut hash, self.waypoint_capture_radius);
        for index in 0..POSITION_TABLE_ENTRIES {
            let designator = UnitRef(index as u32);
            let (x, z) = self.position_table.position(designator);
            mix(&mut hash, u8::from(self.position_table.occupied(designator)));
            mix_i64(&mut hash, x);
            mix_i64(&mut hash, z);
        }
        for bits in self.waypoint_latches {
            mix_u64(&mut hash, bits);
        }
        let mut population: Vec<_> = self.initial_group_population.iter().collect();
        population.sort_unstable_by_key(|(group, _)| **group);
        for (&group, &count) in population {
            mix_u64(&mut hash, u64::from(group));
            mix_u64(&mut hash, u64::from(count));
        }
        mix_bool(&mut hash, self.group_population_captured);
        for value in [self.wind.vector_x, self.wind.vector_z] {
            mix_i64(&mut hash, i64::from(value));
        }
        for value in [self.wind.direction, self.wind.strength, self.wind.jitter, self.wind.rng] {
            mix_u64(&mut hash, u64::from(value));
        }
        mix_u64(&mut hash, u64::from(self.active_player_count));
        mix_bool(&mut hash, self.collisions_enabled);
        for lane in lanes {
            mix_weapon_stores(&mut hash, lane.weapons);
            mix_weapon_stores(&mut hash, lane.weapon_capacity);
        }
        mix_bool(&mut hash, self.rearm_service_pulse);
        match self.landing_cue {
            Some(cue) => {
                mix(&mut hash, 1);
                mix_u64(&mut hash, u64::from(cue.horizontal_distance));
                mix_u64(&mut hash, u64::from(cue.effective_radius));
            }
            None => mix(&mut hash, 0),
        }
        for command in [self.replay_command, self.unsupported_replay_command] {
            match command {
                Some(command) => {
                    mix(&mut hash, 1);
                    mix(&mut hash, command.tag);
                    mix_u64(&mut hash, u64::from(command.parameter));
                }
                None => mix(&mut hash, 0),
            }
        }
        for id in &self.wingman_objects {
            mix_object_id(&mut hash, Some(*id));
        }
        mix_object_id(&mut hash, None);
        for value in [
            self.wingman_command_mailbox,
            self.last_wingman_command,
            self.wingman_event_mailbox.bits(),
        ] {
            mix_u64(&mut hash, u64::from(value));
        }
        mix_i64(&mut hash, self.wingman_handoff_target);
        match self.wingman_behavior_command {
            Some((id, command)) => {
                mix(&mut hash, 1);
                mix_object_id(&mut hash, Some(id));
                mix_u64(&mut hash, u64::from(command));
            }
            None => mix(&mut hash, 0),
        }
        mix_i64(&mut hash, self.wingman_command_goal.0);
        mix_i64(&mut hash, self.wingman_command_goal.1);
        mix_i64(&mut hash, self.wingman_base_goal.0);
        mix_i64(&mut hash, self.wingman_base_goal.1);
        for lane in lanes {
            mix_weapon_slot(&mut hash, Some(lane.selected_weapon));
            mix_object_id(&mut hash, lane.current_target);
            mix_object_id(&mut hash, lane.previous_target);
            for value in [lane.tm_memory_mode, lane.tm_priority_mode, lane.tm_memory_scan_pending] {
                mix_bool(&mut hash, value);
            }
            mix_u64(&mut hash, u64::from(lane.queued_target_scans));
            for slot in &lane.target_memory.slots {
                mix_object_id(&mut hash, slot.id);
                mix_u64(&mut hash, u64::from(slot.weight));
                for value in [slot.position.0, slot.position.1, slot.position.2] {
                    mix_i64(&mut hash, value);
                }
                mix_bool(&mut hash, slot.valid);
            }
            mix_i64(&mut hash, i64::from(lane.target_memory.valid_count));
            mix_u64(&mut hash, lane.target_memory.cursor as u64);
            mix_u64(&mut hash, lane.target_memory.active as u64);
            mix_i64(&mut hash, i64::from(lane.target_memory.presentation_countdown));
            for value in [lane.owner_target_tracking.x, lane.owner_target_tracking.z, lane.owner_target_tracking.y] {
                mix_i64(&mut hash, value);
            }
            mix(&mut hash, lane.owner_target_tracking.valid);
        }
        for value in self.paint_timers.values() {
            mix(&mut hash, value);
        }
        for value in self.unit_scan_state {
            mix(&mut hash, value);
        }
        for value in self.unit_attacked {
            mix(&mut hash, value);
        }
        for bits in self.relational_bits {
            mix_u64(&mut hash, bits);
        }
        for lane in lanes {
            mix_u64(&mut hash, u64::from(lane.fire_quanta));
            mix(&mut hash, lane.cannon_signature_timer);
            mix_u64(&mut hash, u64::from(lane.signature_suppression_countdown));
            mix_bool(&mut hash, lane.signature_suppression_pending);
        }
        // Zero with no pending write is the ordinary mission state before
        // and after the cheat expires. Keep the digest schema
        // stable in that state; only an active/requested freeze differs.
        if self.universe_freeze_countdown != 0 || self.universe_freeze_pending {
            mix_u64(&mut hash, u64::from(self.universe_freeze_countdown));
            mix_bool(&mut hash, self.universe_freeze_pending);
        }
        for lane in lanes {
            match lane.control_record {
                Some(record) => {
                    mix(&mut hash, 1);
                    for byte in record.bytes {
                        mix(&mut hash, byte);
                    }
                }
                None => mix(&mut hash, 0),
            }
            mix_u64(&mut hash, u64::from(lane.stores_rail));
            for value in [lane.rail_animating, lane.rail_reversing] {
                mix_bool(&mut hash, value);
            }
            // The counter is mixed as one byte exactly like the oracle
            // parity bit it generalizes: stock two-rail cycling only ever
            // holds 0/1, so the digest bytes are unchanged for stock play.
            mix(&mut hash, lane.hardpoint_counter as u8);
            mix_bool(&mut hash, lane.efams);
            mix_weapon_slot(&mut hash, lane.pending_hardpoint);
        }
        mix(&mut hash, match self.player_theater {
            cg_mission::Theater::Green => 0,
            cg_mission::Theater::Desert => 1,
            cg_mission::Theater::Snow => 2,
        });

        let mut missiles: Vec<_> = self.missile_states.iter().collect();
        missiles.sort_unstable_by_key(|(key, _)| **key);
        for (&key, state) in missiles {
            mix_u64(&mut hash, u64::from(key));
            for value in [state.own_target, state.owner, state.guidance_range, state.half_range, state.loft_bias, i64::from(state.desired_pitch)] {
                mix_i64(&mut hash, value);
            }
            mix_u64(&mut hash, u64::from(state.desired_yaw));
            mix_bool(&mut hash, state.sidewinder);
        }
        let mut owners: Vec<_> = self.ordnance_owners.iter().collect();
        owners.sort_unstable_by_key(|(key, _)| **key);
        for (&key, &owner) in owners {
            mix_u64(&mut hash, key);
            mix_u64(&mut hash, u64::from(owner));
        }
        let mut payloads: Vec<_> = self.ordnance_payloads.iter().collect();
        payloads.sort_unstable_by_key(|(key, _)| **key);
        for (&key, damage) in payloads {
            mix_u64(&mut hash, key);
            mix_i64(&mut hash, damage.ground);
            mix_i64(&mut hash, damage.air);
        }
        let mut ground: Vec<_> = self.ground_ai.iter().collect();
        ground.sort_unstable_by_key(|(key, _)| **key);
        for (&key, state) in ground {
            mix_u64(&mut hash, key);
            mix(&mut hash, ground_move_code(state.move_verb));
            mix(&mut hash, state.route);
            mix(&mut hash, state.control);
            mix_object_id(&mut hash, state.target);
            mix_object_id(&mut hash, state.previous_target);
            for value in [
                state.desired_speed,
                state.actual_speed,
                i64::from(state.desired_turn),
                i64::from(state.actual_turn),
                state.velocity_accum,
                i64::from(state.last_arc_delta_yaw),
                i64::from(state.engine_sound_pitch),
                i64::from(state.engine_sound_volume),
            ] {
                mix_i64(&mut hash, value);
            }
            for value in [state.desired_turret_yaw, state.actual_turret_yaw] {
                mix_u64(&mut hash, u64::from(value));
            }
            for value in [state.desired_turret_pitch, state.actual_turret_pitch] {
                mix_i64(&mut hash, i64::from(value));
            }
            mix(&mut hash, state.fire_request);
            mix_bool(&mut hash, state.barrel_parity);
            mix(&mut hash, state.recoil_primary);
            mix(&mut hash, state.recoil_secondary);
            if state.move_verb.naval() {
                mix_bool(&mut hash, state.speed_ramp_armed);
                mix_bool(&mut hash, state.speed_ramp_reverse);
                mix(&mut hash, state.fire_mode);
                mix_i64(&mut hash, i64::from(state.launcher_slew_yaw));
            }
        }
        // Player-ground manual-turret state only exists once a ground
        // vehicle is player-bound; the gate keeps the digest schema
        // bit-identical for every aircraft-only session.
        if !self.player_ground.is_empty() {
            let mut manual: Vec<_> = self.player_ground.iter().collect();
            manual.sort_unstable_by_key(|(key, _)| **key);
            for (&key, state) in manual {
                mix_u64(&mut hash, key);
                mix_i64(&mut hash, i64::from(state.trim_yaw));
                mix_i64(&mut hash, i64::from(state.trim_pitch));
                mix_object_id(&mut hash, state.last_lock);
            }
        }
        let mut destruction: Vec<_> = self.destruction.iter().collect();
        destruction.sort_unstable_by_key(|(key, _)| **key);
        for (&key, state) in destruction {
            mix_u64(&mut hash, key);
            mix_u64(&mut hash, u64::from(state.current_type_index));
            mix(&mut hash, move_family_code(state.current_family));
            mix_collision(&mut hash, state.current_collision);
            mix_u64(&mut hash, u64::from(state.detection_radius));
            mix(&mut hash, death_phase_code(state.phase));
            mix_i64(&mut hash, state.death_count);
            mix_i64(&mut hash, state.collapse_reference_alt);
            mix(&mut hash, structure_move_code(state.structure_verb));
            mix(&mut hash, state.move_control);
            mix(&mut hash, state.move_frames);
            mix(&mut hash, state.move_rate);
            mix_u64(&mut hash, u64::from(state.animation_accum));
            mix_u64(&mut hash, u64::from(state.frame));
            mix(&mut hash, state.activity_byte);
            mix(&mut hash, state.state_byte);
            for value in [
                state.kill_bookkept,
                state.collapse_burst_done,
                state.tower_initial_burst_done,
                state.collapse_replacement_done,
            ] {
                mix_bool(&mut hash, value);
            }
        }
        let mut kills: Vec<_> = self.kill_counts.iter().collect();
        kills.sort_unstable_by_key(|(key, _)| **key);
        for (&unit, &count) in kills {
            mix_u64(&mut hash, u64::from(unit));
            mix_u64(&mut hash, u64::from(count));
        }
        hash
    }

    /// Diagnostic-only per-section state hash for divergence triage.
    /// Returns one FNV-1a hash per digest-relevant section so tests can name
    /// the first divergent subsystem without instrumenting the sim.
    #[doc(hidden)]
    pub fn debug_state_sections(&self) -> Vec<(&'static str, u64)> {
        fn hash<T: std::fmt::Debug>(value: &T) -> u64 {
            let text = format!("{value:?}");
            let mut state = 0xcbf2_9ce4_8422_2325u64;
            for byte in text.as_bytes() {
                state ^= u64::from(*byte);
                state = state.wrapping_mul(0x0000_0100_0000_01b3);
            }
            state
        }
        // `HashMap` Debug output iterates in per-process random order, so a
        // raw `hash(&map)` can never match across clients (or even across two
        // maps in one process). Sort entries by key first; the section hash
        // then reflects content, not iteration order.
        fn hash_map<K: Ord + std::fmt::Debug, V: std::fmt::Debug>(
            map: &std::collections::HashMap<K, V>,
        ) -> u64 {
            let mut entries: Vec<(&K, &V)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            hash(&entries)
        }
        vec![
            ("objects", hash(&self.objects.digest())),
            ("tick", hash(&self.tick)),
            ("triggers", hash(&self.triggers.as_ref().map(|runtime| runtime.digest()))),
            ("counter_baseline", hash(&self.counter_baseline)),
            ("mission_state", hash(&self.mission_state)),
            ("mission_ended", hash(&self.mission_ended)),
            ("player_waypoints", hash(&self.player_waypoints)),
            ("npc_waypoints", hash(&self.npc_waypoints)),
            ("highest_waypoint", hash(&self.highest_waypoint)),
            ("active_waypoint", hash(&self.active_waypoint)),
            ("waypoint_capture_radius", hash(&self.waypoint_capture_radius)),
            ("waypoint_latches", hash(&self.waypoint_latches)),
            ("initial_group_population", hash_map(&self.initial_group_population)),
            ("group_population_captured", hash(&self.group_population_captured)),
            ("position_table", hash(&self.position_table)),
            ("wind", hash(&self.wind)),
            ("active_player_count", hash(&self.active_player_count)),
            ("collisions_enabled", hash(&self.collisions_enabled)),
            ("weapons", hash(&self.weapons)),
            ("weapon_capacity", hash(&self.weapon_capacity)),
            ("rearm_service_pulse", hash(&self.rearm_service_pulse)),
            ("landing_cue", hash(&self.landing_cue)),
            ("replay_command", hash(&self.replay_command)),
            ("unsupported_replay_command", hash(&self.unsupported_replay_command)),
            ("wingman_objects", hash(&self.wingman_objects)),
            ("wingman_command_mailbox", hash(&self.wingman_command_mailbox)),
            ("last_wingman_command", hash(&self.last_wingman_command)),
            ("wingman_handoff_target", hash(&self.wingman_handoff_target)),
            ("wingman_behavior_command", hash(&self.wingman_behavior_command)),
            ("wingman_command_goal", hash(&self.wingman_command_goal)),
            ("wingman_base_goal", hash(&self.wingman_base_goal)),
            ("wingman_event_mailbox", hash(&self.wingman_event_mailbox)),
            ("target_memory", hash(&self.target_memory)),
            ("owner_target_tracking", hash(&self.owner_target_tracking)),
            ("paint_timers", hash(&self.paint_timers)),
            ("unit_scan_state", hash(&self.unit_scan_state)),
            ("unit_attacked", hash(&self.unit_attacked)),
            ("relational_bits", hash(&self.relational_bits)),
            ("universe_freeze", hash(&(self.universe_freeze_countdown, self.universe_freeze_pending))),
            ("missile_states", hash_map(&self.missile_states)),
            ("ordnance_owners", hash_map(&self.ordnance_owners)),
            ("ordnance_payloads", hash_map(&self.ordnance_payloads)),
            ("ground_ai", hash_map(&self.ground_ai)),
            ("destruction", hash_map(&self.destruction)),
            ("kill_counts", hash_map(&self.kill_counts)),
            ("pending_effects", hash(&self.pending_effects)),
            ("player_slots", hash(&self.player_slots)),
            ("player", hash(&self.player)),
            ("selected_weapon", hash(&self.selected_weapon)),
            ("current_target", hash(&self.current_target)),
            ("previous_target", hash(&self.previous_target)),
            ("tm", hash(&(self.tm_memory_mode, self.tm_priority_mode, self.tm_memory_scan_pending, self.queued_target_scans))),
            ("fire_quanta", hash(&self.fire_quanta)),
            ("signature", hash(&(self.cannon_signature_timer, self.signature_suppression_countdown, self.signature_suppression_pending))),
            ("stores_rail", hash(&(self.stores_rail, self.rail_animating, self.rail_reversing, self.pending_hardpoint, self.hardpoint_counter))),
            ("radio_message_countdown", hash(&self.radio_message_countdown)),
            ("efams", hash(&self.efams)),
            ("player_theater", hash(&self.player_theater)),
        ]
    }

    /// Register the mission type template for a spawned object. The dead
    /// template is the adjacent mission type-list entry when it exists - the
    /// independent representation of the oracle's `type_record += 0x100`
    /// live-to-dead transition.
    pub fn register_object_type(&mut self, id: ObjectId, registration: ObjectTypeRegistration) {
        let side = self.tuning_side_for_object(id);
        self.register_object_type_for_side(id, registration, side);
    }

    /// `register_object_type` with an explicit tuning side. Hosts use this
    /// for player aircraft: player slots are not yet installed when their
    /// type registration runs, so flag-based classification cannot see
    /// them - the host knows they are `TuningSide::Player`. `None` is
    /// stock (neutral objects, ordnance, wrecks, effects, debris).
    pub fn register_object_type_for_side(
        &mut self,
        id: ObjectId,
        mut registration: ObjectTypeRegistration,
        side: Option<TuningSide>,
    ) {
        // Scale hull once on construction: the registration's hit_points
        // becomes the scaled max-health consumed by respawn/repair paths,
        // and a freshly spawned object whose hull still equals the stock
        // count receives the scaled initial hull. The dead-type template
        // is a wreck - always stock.
        if let Some(side) = side {
            let group = *self.tuning.group(side);
            if !group.is_stock() && registration.hit_points > 0 {
                let stock = registration.hit_points;
                registration.hit_points = group.scale_hit_points(stock);
                if let Some(object) = self.objects.get_mut(id) {
                    if object.hull == stock {
                        object.hull = registration.hit_points;
                    }
                }
            }
        }
        let object_facts = self
            .objects
            .get(id)
            .map(|object| (object.flags, object.behavior));
        // cg-mission's coarse classifier has no SOCK entry. Byte decode puts
        // a dead windsock in the TOWR death body, so retain that oracle fact
        // here even before the mission crate can classify the raw verb.
        if object_facts.map(|(_, behavior)| behavior) == Some(crate::object::Behavior::Windsock)
            && registration.family == MoveFamily::Other
        {
            registration.family = MoveFamily::Towr;
        }
        let object_flags = object_facts
            .map(|(flags, _)| flags)
            .unwrap_or(registration.flags);
        // Mission spawn/reset initialization clears this object's AI-state
        // paint byte before any later successful LOS probe can write 3.
        self.reset_object_ai_paint_timer(id.index);
        self.destruction.insert(
            object_key(id.index, id.generation),
            DestructionState::new(registration, object_flags, id.index),
        );
    }

    /// Install raw .AI move-verb/template byte facts that the coarse public
    /// MoveFamily cannot represent. This additive interface exists so hosts
    /// can bind `TIPS` and the type-record move triple without changing the
    /// original ObjectTypeRegistration struct literal. Values are truncated
    /// to the oracle byte lanes +0xae/+0xaf/+0xb0.
    pub fn configure_object_move_behavior(
        &mut self,
        id: ObjectId,
        move_verb: &str,
        move_rate: Option<i32>,
        move_control: Option<i32>,
        move_frames: Option<i32>,
    ) {
        if let Some(state) = self.destruction.get_mut(&object_key(id.index, id.generation)) {
            let verb = StructureMoveVerb::from_move_verb(move_verb);
            if verb != StructureMoveVerb::None {
                state.structure_verb = verb;
            }
            state.move_rate = move_rate.unwrap_or(0) as u8;
            state.move_control = move_control.unwrap_or(0) as u8;
            state.move_frames = move_frames.unwrap_or(0) as u8;
        }
    }

    /// Install the per-object cadence lanes that common object
    /// construction `00437242..00437254` fills from the second master-RNG
    /// draw: DAT_00486d80 (the live verb's spawn/cadence counter - the
    /// PUFF/CPUF emission lane) and DAT_00484d80 (the animated-structure
    /// animation accumulator). Hosts pass the draw result already consumed
    /// in oracle order.
    ///
    /// Lane DAT_00486d80 is shared with caseD's descent channel, so the
    /// seed also lands on `dynamics.descent`: objects whose verb never
    /// ticks the emission counter keep showing the draw until flight
    /// integration overwrites it, exactly like the oracle lane.
    ///
    /// `0043711d`/`00437122` are the shared init tail used by aircraft and
    /// structure constructors; ground-vehicle and windsock constructors
    /// run a different init that leaves both lanes zeroed (c1m4 tick-0
    /// capture: every behavior-3 and behavior-5 slot reads 0 in both
    /// DAT_00486d80 and DAT_00484d80).
    pub fn seed_object_cadence_lanes(&mut self, id: ObjectId, value: u32) {
        let Some(object) = self.objects.get_mut(id) else {
            return;
        };
        if matches!(
            object.behavior,
            crate::object::Behavior::Vehicle | crate::object::Behavior::Windsock
        ) {
            return;
        }
        object.dynamics.descent = value as i32;
        if let Some(state) = self.destruction.get_mut(&object_key(id.index, id.generation)) {
            state.emission_counter = value;
            state.animation_accum = value;
        }
    }

    /// Read-back of the oracle `DAT_00486d80` lane for semantic export.
    /// The PUFF/CPUF emission verbs own it as their cadence counter and
    /// the ground turret servos (0045a0e4/0045a443/0045a842) own it as
    /// the actual turret-pitch rail; every other object shows
    /// `dynamics.descent` - the common-init draw until caseD flight
    /// integration writes the descent channel each tick.
    pub fn object_descent_lane(&self, id: ObjectId) -> i32 {
        if let Some(state) = self.destruction.get(&object_key(id.index, id.generation)) {
            if matches!(
                state.structure_verb,
                StructureMoveVerb::Puff | StructureMoveVerb::Cpuf
            ) {
                return state.emission_counter as i32;
            }
        }
        if let Some(state) = self.ground_ai.get(&object_key(id.index, id.generation)) {
            return state.actual_turret_pitch;
        }
        // The guided-missile constructor (004a846d:64-71) owns the lane as
        // its loft-bias tier (initial = one of 0x1c71c700/0xe38e380/
        // 0x71c71c0 by half-range; terminal entry cancels it to zero).
        // Kill-self leaves the lane untouched, and the effect constructors
        // never store to it either - a retired missile keeps showing its
        // last tier even after the slot is reclaimed (unlike `0048ad80`,
        // which the common tail resets to -1).
        if let Some(state) = self.missile_states.get(&id.index).copied().or_else(|| {
            self.retired_missile_states
                .get(&id.index)
                .copied()
                .map(|(_, state)| state)
        }) {
            return state.loft_bias as i32;
        }
        self.objects
            .get(id)
            .map(|object| if object.unit.is_some() { object.dynamics.descent } else { 0 })
            .unwrap_or(0)
    }

    /// Read-back of the oracle `DAT_0048ed80` lane for semantic export.
    /// The TRCK/TRAC ground chassis bodies own it as their desired-speed
    /// rail (0045e048/0045e476); every other object shows
    /// `dynamics.rotor_rail` - the rotor actuator rail written by caseD
    /// flight integration.
    pub fn object_rail_lane(&self, id: ObjectId) -> i32 {
        if let Some(state) = self.ground_ai.get(&object_key(id.index, id.generation)) {
            return state.desired_speed as i32;
        }
        self.objects
            .get(id)
            .map(|object| if object.unit.is_some() { object.dynamics.rotor_rail } else { 0 })
            .unwrap_or(0)
    }

    /// Read-back of the oracle `DAT_00492d80` lane for semantic export.
    /// The wheeled TRCK chassis owns it as its steering servo target
    /// (0045e048); the tracked TRAC body never writes it, so tracked and
    /// non-ground objects show the shared dynamics gear channel.
    pub fn object_gear_lane(&self, id: ObjectId) -> i32 {
        if let Some(state) = self.ground_ai.get(&object_key(id.index, id.generation)) {
            if !state.move_verb.tracked() {
                return state.desired_turn as i32;
            }
        }
        // Dynamic spawns show lane residue: ordnance constructors never
        // touch the lane (0 in first-generation slots) while BOOM-family
        // effects carry their flipbook frame index in it.
        self.objects
            .get(id)
            .map(|object| {
                if object.unit.is_some() {
                    object.dynamics.gear_channel
                } else {
                    self.effect_frame_lane.get(&id.index).copied().unwrap_or(0)
                }
            })
            .unwrap_or(0)
    }

    /// Read-back of the oracle `DAT_00488d80` lane for semantic export.
    /// TRAC owns it as the applied yaw-rate control (0045e476) and TRCK
    /// as the integrated circular-arc yaw delta, written only on arc
    /// ticks (0045e048:174); every other object shows `dynamics.yaw_rate`.
    pub fn object_yaw_rate_lane(&self, id: ObjectId) -> i32 {
        if let Some(state) = self.ground_ai.get(&object_key(id.index, id.generation)) {
            return if state.move_verb.tracked() {
                state.actual_turn as i32
            } else {
                state.last_arc_delta_yaw as i32
            };
        }
        self.objects
            .get(id)
            .map(|object| {
                if object.unit.is_some() {
                    object.dynamics.yaw_rate
                } else if matches!(
                    object.behavior,
                    crate::object::Behavior::Debris | crate::object::Behavior::Effect
                ) {
                    // `004386d1` writes the angular-spin lane
                    // (`shr eax,3` of draw 1) into `00488d80`; the TOSS
                    // body applies it to yaw+roll every tick. The effect
                    // constructors leave the lane unwritten, so a reclaimed
                    // slot keeps showing the previous occupant's residue -
                    // carried into `rotor` at spawn.
                    object.rotor as i32
                } else {
                    0
                }
            })
            .unwrap_or(0)
    }

    /// Read-back of the oracle `DAT_00494d80` lane for semantic export.
    /// The wheeled TRCK chassis owns it as its actual-speed servo
    /// (0045e048:126); the tracked TRAC body and every other object show
    /// the shared dynamics lift lane.
    pub fn object_lift_lane(&self, id: ObjectId) -> i32 {
        if let Some(state) = self.ground_ai.get(&object_key(id.index, id.generation)) {
            if !state.move_verb.tracked() {
                return state.actual_speed as i32;
            }
        }
        self.objects
            .get(id)
            .map(|object| if object.unit.is_some() { object.dynamics.lift_inst } else { 0 })
            .unwrap_or(0)
    }

    /// Install the POS bytes that seed a ground vehicle's route and control
    /// state (ai-vehicles-spec §2). `field2` is the initial route byte and
    /// `field3` the control/capability byte written verbatim by the oracle
    /// POS loader; ROUT/SETA later replace the same bytes.
    pub fn configure_ground_vehicle(
        &mut self,
        id: ObjectId,
        move_verb: &str,
        initial_route: u8,
        control: u8,
    ) {
        if let Some(move_verb) = GroundMoveVerb::from_move_verb(move_verb) {
            self.ground_ai.insert(
                object_key(id.index, id.generation),
                GroundAiState::new(move_verb, initial_route, control),
            );
        }
    }

    /// Test/debug visibility into the byte-analogue vehicle control state.
    pub fn ground_ai_state(&self, id: ObjectId) -> Option<GroundAiState> {
        self.ground_ai.get(&object_key(id.index, id.generation)).copied()
    }

    /// Install the POS bytes that seed an NPC helicopter's route and AI
    /// capability state. `field2` is the initial compiled route byte and
    /// `field3` the control/capability byte written verbatim by the oracle
    /// POS loader; ROUT/SETA later replace the same byte lanes.
    pub fn configure_aircraft(
        &mut self,
        id: ObjectId,
        move_verb: &str,
        initial_route: u8,
        control: u8,
    ) {
        if let Some(move_verb) = AircraftMoveVerb::from_move_verb(move_verb) {
            // Secondary hook 00437c7b mutates DAT_0046c580 internally, but
            // placement loader 00437b19 then writes POS byte 3 verbatim over
            // that lane. configure_aircraft represents the post-loader state,
            // so the hook mutation must not survive here.
            let mut state = AircraftAiState::new(move_verb, initial_route, control);
            if move_verb == AircraftMoveVerb::Wing {
                // The same hook replaces common-init ammunition [32,6,10]
                // with rockets=0x17, class2=6, class3=8.
                state.ammo = cg_mission::WING_SECONDARY_AMMO;
                // DAT_004a3580[obj] ^= 4 pre-arms the gear actuator
                // direction latch toward retraction, so the first airborne
                // gear request steps the rail down instead of rejecting at
                // the deployed endpoint and waiting a direction toggle.
                state.gear_reversing = true;
            }
            // Finite-ammunition tuning scales the byte lanes once at
            // construction (round-half-up, saturated at the byte ceiling).
            // Stock profiles leave the lanes untouched.
            let flags = self.objects.get(id).map(|object| object.flags).unwrap_or(0);
            if let Some(side) = self.tuning_side_for_index(id.index, flags) {
                let group = *self.tuning.group(side);
                if !group.is_stock() {
                    state.ammo = state.ammo.map(|rounds| group.scale_ammo_byte(rounds));
                }
            }
            self.helicopter_ai.insert(
                object_key(id.index, id.generation),
                state,
            );
        }
    }

    /// Test/debug visibility into the byte-analogue NPC helicopter state.
    pub fn aircraft_ai_state(&self, id: ObjectId) -> Option<AircraftAiState> {
        self.helicopter_ai.get(&object_key(id.index, id.generation)).copied()
    }

    /// Guided-missile guidance state by raw slot (`8ad80` own-target lane
    /// analogue among others). Keyed by index like the oracle lane arrays.
    pub fn missile_state(&self, index: u32) -> Option<MissileState> {
        self.missile_states.get(&index).copied()
    }

    /// Effect-verb visual role exactly as the object-loop dispatcher resolves
    /// it: the constructor-owned side lane wins, while legacy constructors that
    /// wrote their tag into the exported `00488d80` spin lane use `rotor` as
    /// the fallback. Presentation must use this resolved value rather than
    /// re-reading `rotor`, because residue-honest effect constructors leave
    /// that spin lane to the previous slot occupant.
    pub fn effect_visual_role(&self, index: u32, rotor_fallback: i64) -> i64 {
        self.effect_role_lane
            .get(&index)
            .copied()
            .unwrap_or(rotor_fallback)
    }

    /// Low byte of the oracle `DAT_00492d80` frame cell for animated
    /// structure move verbs. The oracle's `1PRT`/`FACE` plot prologues copy
    /// exactly this byte into the template-selected face-animation register;
    /// the cell's upper bits are internal move-prologue residue. Effect
    /// objects use the separate slot-residue lane exported by
    /// [`Sim::effect_frame`].
    pub fn structure_animation_frame(&self, id: ObjectId) -> u8 {
        self.destruction
            .get(&object_key(id.index, id.generation))
            .map(|state| state.frame as u8)
            .unwrap_or(0)
    }

    /// Oracle `DAT_00492d80` flipbook-frame lane for visual effect playback.
    /// This is a slot lane rather than a generation-keyed object field, exactly
    /// like the oracle parallel array; callers restrict consumption to the
    /// effect population.
    pub fn effect_frame(&self, index: u32) -> i32 {
        self.effect_frame_lane.get(&index).copied().unwrap_or(0)
    }

    /// `DAT_0048ad80` residue for a slot whose last occupant was a retired
    /// guided missile: kill-self does not touch the oracle lane, so the
    /// dead slot still exports its last own-target value. The recorded
    /// generation must match the occupying object - a reclaimed slot's
    /// newer object invalidates the residue (the allocator wrote -1).
    pub fn retired_target_link(&self, index: u32, generation: u32) -> Option<i64> {
        self.retired_missile_state(index, generation)
            .map(|state| state.own_target)
    }

    /// Residue of a retired guided missile's parallel guidance state: the
    /// oracle's `00486d80` loft tier, `0048ad80` own-target, and sibling
    /// lanes persist past kill-self until a constructor reclaims the slot.
    /// The recorded generation must match the occupying object.
    pub fn retired_missile_state(&self, index: u32, generation: u32) -> Option<MissileState> {
        self.retired_missile_states
            .get(&index)
            .copied()
            .filter(|&(retired_generation, _)| retired_generation == generation)
            .map(|(_, state)| state)
    }

    /// Launcher-side guided-missile back-link (`DAT_0049ed80` analogue).
    /// Returns the linked object slot and its independent guidance state when
    /// both are still represented. The link is deliberately launcher-owned:
    /// it is clobbered by that launcher's next guided launch rather than by
    /// scanning for the youngest missile.
    pub fn launcher_linked_missile(&self, launcher_index: u32) -> Option<(u32, MissileState)> {
        let missile_index = self.launcher_missile_links.get(&launcher_index).copied()?;
        let state = self.missile_states.get(&missile_index).copied()?;
        Some((missile_index, state))
    }

    /// Ordnance owner-link read-back (`DAT_0049ed80` for projectiles and
    /// damaging effects; for CHUNK debris the same table carries the
    /// `DAT_0048ad80` parent-wreck link written by `004386d1`). Callers
    /// select which lane the value denotes from the object behavior.
    pub fn ordnance_owner_link(&self, id: ObjectId) -> Option<u32> {
        self.ordnance_owners.get(&object_key(id.index, id.generation)).copied()
    }

    /// Persistent positional sound-loop binding for one generation-checked
    /// object. A zero range class means no positional loop, as in the oracle.
    pub fn object_sound_loop(&self, id: ObjectId) -> Option<ObjectSoundLoop> {
        self.object_sound_loops
            .get(&object_key(id.index, id.generation))
            .copied()
            .filter(|sound| sound.range_class != 0)
    }

    /// All persistent positional sound-loop bindings for the host scanner.
    pub fn object_sound_loops(&self) -> &std::collections::HashMap<u64, ObjectSoundLoop> {
        &self.object_sound_loops
    }

    /// Positional one-shot constructor events since the last drain. These
    /// are deliberately separate from trigger/flat presentation effects so
    /// the host can apply oracle range, pan, and distance-rate semantics.
    pub fn drain_positional_sound_events(&mut self) -> Vec<PositionalSoundEvent> {
        std::mem::take(&mut self.positional_sound_events)
    }

    /// Kill reports since the last drain — observer-feed presentation
    /// output, consumed at the same host cadence as the other drains.
    pub fn drain_kill_events(&mut self) -> Vec<KillEvent> {
        std::mem::take(&mut self.kill_events)
    }

    /// Non-positional direct mixer-voice constructor reports since the last
    /// drain. They carry no simulation state and must be consumed by both
    /// interactive and deterministic hosts.
    pub fn drain_direct_voice_events(&mut self) -> Vec<DirectVoiceEvent> {
        std::mem::take(&mut self.direct_voice_events)
    }

    /// DAT_004aa7a8 paint timer for an object-table slot.
    pub fn paint_timer(&self, index: u32) -> u8 {
        self.paint_timers.get(index)
    }

    /// The object-AI reset half of the paint-timer lifecycle. Spawn/reset
    /// paths in the oracle clear this byte before the LOS helper can write 3.
    pub fn reset_object_ai_paint_timer(&mut self, index: u32) {
        self.paint_timers.set(index, 0);
    }

    /// Current runtime type index for a registered object. When destruction
    /// retemplates it, this advances exactly like the oracle's type pointer.
    pub fn object_type_index(&self, id: ObjectId) -> Option<u32> {
        self.destruction
            .get(&object_key(id.index, id.generation))
            .map(|state| state.current_type_index)
    }

    /// Fixed-table snapshot consumed by the oracle object-section writer
    /// (`savegame_objects_write` 00437a18). The scan deliberately includes
    /// vacant-low-flag and unregistered objects: `cg_mission::savegame_placement`
    /// owns the exact activity/type-index qualification, while this snapshot
    /// preserves oracle slot order and the mutable route/control byte lanes.
    pub fn savegame_object_states(&self) -> Vec<cg_mission::PosObjectState> {
        self.objects
            .iter_indexed()
            .map(|(index, object)| {
                let id = ObjectId { index, generation: object.generation };
                let (route_waypoint, control_state) = self.objects.route_control(id).unwrap_or((0, 0));
                cg_mission::PosObjectState {
                    // The independent player registration uses u32::MAX as a
                    // host sentinel because the ownship is not bound to a
                    // mission .AI record. The oracle object-section writer's
                    // low-index exception is nevertheless type ten - the
                    // player-aircraft record - so emit that oracle index here.
                    type_index: if self.player.map(|player| player.index) == Some(index) {
                        10
                    } else {
                        self.object_type_index(id).unwrap_or(0)
                    },
                    flags: object.flags,
                    unit: object.unit.map(|unit| unit.0 as u8).unwrap_or(0),
                    route_waypoint,
                    control_state,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    yaw: object.yaw,
                    pitch: object.pitch,
                    roll: object.roll,
                }
            })
            .collect()
    }

    /// Collision geometry for the object's *current* type pointer. Dead/wreck
    /// retemplating advances this exactly like the oracle's adjacent type
    /// record; unregistered dynamic/test objects retain the legacy fallback.
    pub fn collision_profile_at(&self, index: u32, object: &crate::object::Object) -> CollisionProfile {
        self.destruction
            .get(&object_key(index, object.generation))
            .map(|state| state.current_collision)
            .unwrap_or_else(|| CollisionProfile::fallback(object.behavior))
    }

    /// Registered .AI object class for template-dependent services. Dynamic
    /// unregistered objects have class zero and therefore cannot be FARPs.
    /// Public for read-only observer telemetry (map glyph selection);
    /// callers must not use it to mutate simulation state.
    pub fn object_class_at(&self, index: u32, object: &crate::object::Object) -> i32 {
        self.destruction
            .get(&object_key(index, object.generation))
            .map(|state| state.registration.object_class)
            .unwrap_or(0)
    }

    fn terrain_height_at(&self, x: i64, z: i64) -> Option<i64> {
        self.flight
            .as_ref()
            .map(|flight| (flight.terrain_height)(x as i32, z as i32) as i64)
    }

    fn terrain_is_water(&self, x: i64, z: i64) -> bool {
        self.flight
            .as_ref()
            .and_then(|flight| flight.terrain_character.as_ref())
            .map(|probe| probe(x as i32, z as i32) >= WATER_TERRAIN_CHARACTER_MIN)
            .unwrap_or(false)
    }

    /// Failure target of the oracle every-8 target-cache refresh: the three
    /// fire-control command lanes are zeroed and current target becomes -1.
    /// The tracking triple and tracking-valid byte deliberately remain stale.
    fn clear_fire_control_and_current_target(&mut self) {
        if let Some(player_id) = self.player {
            if let Some(player) = self.objects.get_mut(player_id) {
                player.dynamics.desired_gun_elevation = 0;
                player.dynamics.desired_rocket_pitch_offset = 0;
                player.dynamics.desired_rocket_yaw_offset = 0;
                player.dynamics.desired_gun_azimuth = 0;
                player.dynamics.desired_secondary_gun_elevation = 0;
                player.dynamics.desired_secondary_gun_azimuth = 0;
            }
        }
        self.current_target = None;
    }

    /// Oracle every-8-tick owner target-cache refresh. Direct mode copies a
    /// visible live target triple and writes byte 1; memory mode copies the
    /// active memorized triple and that slot's plain LOS-valid byte. Failure
    /// never clears the cache or its valid byte.
    fn refresh_owner_target_tracking(&mut self) {
        if self.tm_memory_mode {
            let mut memory_slot = self.target_memory.slots[self.target_memory.active];
            if memory_slot.id.is_none() {
                if !self.memory_cycle() {
                    self.clear_fire_control_and_current_target();
                    return;
                }
                memory_slot = self.target_memory.slots[self.target_memory.active];
            }
            if let Some(id) = memory_slot.id {
                self.current_target = Some(id);
                self.owner_target_tracking.x = memory_slot.position.0;
                self.owner_target_tracking.z = memory_slot.position.2;
                self.owner_target_tracking.y = memory_slot.position.1;
                self.owner_target_tracking.valid = u8::from(memory_slot.valid);
            } else {
                self.clear_fire_control_and_current_target();
            }
            return;
        }

        let visible = self.current_target.and_then(|target| {
            self.player.and_then(|observer_id| {
                // Retention follows the acquisition range profile: a lock
                // taken inside the observer's tuned radius must not be
                // dropped by re-imposing the target's stock visibility
                // radius on the every-8 refresh.
                let observer_flags = self.objects.get(observer_id).map(|object| object.flags).unwrap_or(0);
                self.objects
                    .get(target)
                    .filter(|object| object.has_scan_identity())
                    .filter(|object| {
                        self.observer_line_of_sight_clear(
                            observer_id.index,
                            observer_flags,
                            target.index,
                            object,
                        )
                    })
                    .map(|object| (target, object.x, object.z, object.alt))
            })
        });
        if let Some((_, x, z, alt)) = visible {
            self.owner_target_tracking.x = x;
            self.owner_target_tracking.z = z;
            self.owner_target_tracking.y = alt;
            self.owner_target_tracking.valid = 1;
        } else {
            self.clear_fire_control_and_current_target();
        }
    }

    /// Advance the wind stream and time-decayed player signature cells at
    /// the start of the oracle-equivalent object phase.
    fn advance_environment_and_signature_state(&mut self) -> (i32, i32) {
        // The oracle increments its mission tick at the top of the frame and
        // wind_update runs inside the object-update phase. This sim increments
        // at the tail, so the oracle-equivalent object-phase tick is +1 here.
        self.wind.update(self.tick + 1, &self.wind_segments);
        self.decay_player_signature_cells();
        (self.wind.vector_x, self.wind.vector_z)
    }

    /// caseD per-object signature cells decay inside the object phase, before
    /// the scan/fire dispatch in that same phase. Runs once per player lane
    /// per tick in multiplayer (the oracle's per-object lanes each decay in
    /// their own object's turn).
    fn decay_player_signature_cells(&mut self) {
        let object_phase_tick = self.tick + 1;
        // DAT_004aa2d0 is a dword on the oracle's four-tick decay cadence.
        // DELIBERATE HOST DIVERGENCE: the decay decrement is removed, so
        // the suppression lane is a binary state - nonzero forever once the
        // cheat activates it, zero when the host cancels. The oracle's
        // 900-count (~60 s) expiry does not exist in this engine; the cheat
        // menu owns the off edge. Non-cheat play is bit-identical because
        // the lane is zero throughout. DAT_004a6d80 is a byte on even ticks
        // and keeps its oracle decay - it is the cannon-noise timer, not a
        // cheat lane.
        if object_phase_tick & 1 == 0 && self.cannon_signature_timer != 0 {
            self.cannon_signature_timer -= 1;
        }
        // Command tag 5 is dispatched inside caseD after the oracle's
        // countdown-decay position. Applying the packet here preserves the
        // oracle write boundary: the freshly written 900 is never consumed
        // by a same-tick decay quantum.
        if self.signature_suppression_pending {
            self.signature_suppression_pending = false;
            self.signature_suppression_countdown = 900;
        }
    }

    /// Player death/crash state: hull at or below zero - from terrain
    /// impact, object collision, weapon or blast damage - ends the mission
    /// as a loss once the destruction machine has consumed the airframe. The
    /// oracle's WIN/LOSE/END state write for player death is the LOSE branch.
    /// Whether `index` occupies an active player-aircraft slot. Every active
    /// multiplayer lane's object is a player; in single-player/replay runs
    /// `player_slots` is empty and `self.player` is the only one.
    pub fn is_player_slot(&self, index: u32) -> bool {
        if self.player_slots.is_empty() {
            self.player.map(|object_id| object_id.index) == Some(index)
        } else {
            self.player_slots
                .iter()
                .any(|lane| lane.object.map(|object| object.index) == Some(index))
        }
    }

    /// Tuning side governing `id`'s construction-time scaling (health,
    /// registration max-health). Player slots - and the single-player
    /// `self.player` - always map to `TuningSide::Player` regardless of
    /// team flags: in multiplayer every human helicopter shares the player
    /// profile while friendly NPCs use `Allies`. Ordnance, effects,
    /// debris, and wreck-side behaviors never tune; objects without a
    /// team tag are stock (`None`).
    pub fn tuning_side_for_object(&self, id: ObjectId) -> Option<TuningSide> {
        if self.is_player_slot(id.index) {
            return Some(TuningSide::Player);
        }
        let object = self.objects.get(id)?;
        match object.behavior {
            crate::object::Behavior::Projectile
            | crate::object::Behavior::Bullet
            | crate::object::Behavior::Hellfire
            | crate::object::Behavior::Stinger
            | crate::object::Behavior::Debris
            | crate::object::Behavior::Effect => return None,
            _ => {}
        }
        GameplayTuning::side_for_team_flags(object.flags)
    }

    /// Tuning side of an observer unit for scan/fire decisions, keyed on
    /// the live object's team flags. Player slots resolve to
    /// `TuningSide::Player`; untagged observers are stock (`None`).
    pub(super) fn tuning_side_for_index(&self, index: u32, flags: u32) -> Option<TuningSide> {
        if self.is_player_slot(index) {
            return Some(TuningSide::Player);
        }
        GameplayTuning::side_for_team_flags(flags)
    }

    /// Diagnostic readout of the per-object detection-radius lane used by
    /// every scan/LOS consumer, in oracle object-position units. Exists for
    /// headless probes validating engagement-range fidelity.
    pub fn object_detection_radius(&self, id: ObjectId) -> Option<i64> {
        let object = self.objects.get(id)?;
        Some(self.detection_radius(id.index, object))
    }

    /// Resolve which player platform owns one observer object slot in
    /// multiplayer lane order. The static lane table is authoritative for
    /// nonlocal slots; single-player (and the active local workspace before
    /// lane initialization) falls back to the installed player platform.
    pub(super) fn player_platform_for_observer(
        &self,
        observer_index: u32,
    ) -> Option<crate::vehicle::PlayerPlatform> {
        self.player_slots
            .iter()
            .find(|lane| lane.object.map(|id| id.index) == Some(observer_index))
            .map(|lane| lane.platform)
            .or_else(|| {
                (Some(observer_index) == self.player.map(|id| id.index)).then_some(self.player_platform)
            })
    }

    /// Candidate-radius gate for one observer's acquisition scan: the
    /// target's stored detection radius scaled by the OBSERVER's group
    /// range percent. Stock observers (and a stock profile) return the
    /// radius unchanged, keeping every oracle comparison byte-identical.
    pub(super) fn observer_scan_radius(
        &self,
        observer_index: u32,
        observer_flags: u32,
        candidate_index: u32,
        candidate: &crate::object::Object,
    ) -> u32 {
        let base = self.detection_radius(candidate_index, candidate);
        let base = if base < 0 { 0 } else { base as u64 }.min(u32::MAX as u64) as u32;
        let base = match self.tuning_side_for_index(observer_index, observer_flags) {
            Some(side) => self.tuning.group(side).scale_scan_radius(base),
            None => base,
        };
        // Per-platform sensor reach for player observers: an invented
        // observer-side term (the oracle's scan range is purely the target's
        // detection radius). Exact identity at the Comanche/standard-ground
        // 1.0 scale. Resolving the lane by object slot is important in
        // multiplayer because ground vehicles otherwise fall back to the
        // compatibility aircraft profile and would inherit Comanche reach.
        let Some(platform) = self.player_platform_for_observer(observer_index) else {
            return base;
        };
        let sensor_range_scale = match platform {
            crate::vehicle::PlayerPlatform::Aircraft(vehicle) => vehicle.sensor_range_scale,
            crate::vehicle::PlayerPlatform::Ground(vehicle) => vehicle.scan.sensor_range_scale,
        };
        ((base as u64 * sensor_range_scale as u32 as u64) >> 16).min(u32::MAX as u64) as u32
    }

    /// Line of sight under the observer's tuned range profile: identical
    /// to `object_line_of_sight_clear` for stock observers, and consistent
    /// with the acquisition gate for tuned ones (engagement validity must
    /// not re-impose the target's stock visibility radius).
    pub(super) fn observer_line_of_sight_clear(
        &self,
        observer_index: u32,
        observer_flags: u32,
        target_index: u32,
        target: &crate::object::Object,
    ) -> bool {
        let radius =
            self.observer_scan_radius(observer_index, observer_flags, target_index, target);
        self.object_line_of_sight_clear_with_radius(observer_index, target_index, radius)
    }

    /// Canonical player object for mission-global condition reads (trigger
    /// WorldState). In multiplayer this is always slot 0's lane so every
    /// client resolves the same object; single-player has only `self.player`.
    pub(crate) fn canonical_player_id(&self) -> Option<ObjectId> {
        match self.player_slots.first() {
            Some(lane) => lane.object,
            None => self.player,
        }
    }

    /// Canonical weapon stores for trigger ammo conditions - slot 0's lane.
    pub(crate) fn canonical_weapon_stores(&self) -> WeaponStores {
        match self.player_slots.first() {
            Some(lane) => lane.weapons,
            None => self.weapons,
        }
    }

    /// Canonical selected weapon for the WEAP trigger condition - slot 0's.
    pub(crate) fn canonical_selected_weapon(&self) -> WeaponSlot {
        match self.player_slots.first() {
            Some(lane) => lane.selected_weapon,
            None => self.selected_weapon,
        }
    }

    /// Whether the canonical player platform can ever fire one weapon slot.
    /// Aircraft use their authored disabled-class mask. Ground platforms use
    /// the fixed armament table instead: a lane absent from that table is
    /// zero from spawn and can never be rearmed, so mission-script exhaustion
    /// warnings for it are meaningless. Ground entries with zero roster
    /// capacity still count as capability because the preflight hardpoint
    /// fit can load the lane; the table entry is what makes its discharge
    /// and selection semantics exist.
    pub(crate) fn canonical_weapon_capability(&self, slot: WeaponSlot) -> bool {
        let platform = match self.player_slots.first() {
            Some(lane) => lane.platform,
            None => self.player_platform,
        };
        match platform {
            crate::vehicle::PlayerPlatform::Aircraft(vehicle) => {
                !slot.disabled_by(vehicle.disabled_weapons)
            }
            crate::vehicle::PlayerPlatform::Ground(ground) => {
                ground.weapons.iter().any(|weapon| weapon.slot == slot)
            }
        }
    }

    /// Canonical current-target link for TARG trigger conditions - slot 0's.
    pub(crate) fn canonical_current_target(&self) -> Option<ObjectId> {
        match self.player_slots.first() {
            Some(lane) => lane.current_target,
            None => self.current_target,
        }
    }

    fn apply_player_death_state_if_needed(&mut self) {
        if self.mission_state != 0 {
            return;
        }
        if self.player_slots.is_empty() {
            let player_dead = self
                .player
                .and_then(|id| self.objects.get(id))
                .map(|object| object.hull <= 0)
                .unwrap_or(false);
            if player_dead {
                self.mission_state = 3;
            }
            return;
        }
        if self.player_slots.len() < 2 {
            // A one-lane roster keeps the single-pilot loss latch, keyed by
            // lane membership rather than the local slot so every client
            // latches the same state. With two or more lanes the oracle
            // death turn enters the respawn initializer `00437eac`
            // (`cmp [0x40eb48],2; jae`) instead of the lose/retemplate
            // branch, so the shared mission stays running and the host
            // re-seats the dead slot through `mp_respawn_player`.
            let player_dead = self
                .player_slots
                .iter()
                .filter_map(|lane| lane.object)
                .any(|id| self.objects.get(id).map(|object| object.hull <= 0).unwrap_or(false));
            if player_dead {
                self.mission_state = 3;
            }
        }
    }

    /// Oracle latch consumption: byte-6 bits 0x01/0x04 are actuator start
    /// pulses and byte-7 bits 0x10/0x20 are targeting one-shots. Each is
    /// consumed by this tick's snapshot of the record (the persistent
    /// actuator/scan state it triggered lives elsewhere), so the latch bits
    /// clear after their first consuming tick exactly as the oracle
    /// consumers clear them. Byte-6 bit 0x02 is the rotor-enable level -
    /// the PLYR secondary hook (00437d6a) arms it at construction and the
    /// oracle lane holds it for the whole sortie (c1m4 capture:
    /// `control=0000000000000200` persists past tick 60), so it is not a
    /// consumed pulse. Axes, collective, weapon class, mode bits, and the
    /// trigger-held level persist untouched for the rest of the generation.
    /// Re-derive the control-record quanta byte from the live accumulators:
    /// high nibble queued target scans, low nibble fire quanta - the same
    /// nibble pair oracle consumers drain in place on DAT_0046ed84.
    fn sync_oracle_control_record_quanta(&mut self) {
        if let Some(record) = self.oracle_control_record.as_mut() {
            record.set_quanta_byte(
                self.fire_quanta as u8,
                self.queued_target_scans.min(15) as u8,
            );
        }
    }

    /// Actuator-pulse write-back (004a7ec0:984): the rotor bit `0x02` stays
    /// armed in the record while the rail ramps ±0x200000 per tick and is
    /// cleared only on the saturation tick that toggles the direction flag.
    /// `rotor_moving` already models the armed traversal, so the record bit
    /// clears when the rail is parked at an endpoint with no motion armed.
    /// The gear/stores bits share this contract in the oracle but are
    /// consumed instantly here - no replayed generation has armed them yet.
    fn sync_oracle_control_record_actuator_bits(&mut self) {
        let Some(player) = self.player.and_then(|id| self.objects.get(id)) else {
            return;
        };
        let rail = player.dynamics.rotor_rail;
        if player.dynamics.rotor_moving || (rail != 0 && rail != 1 << 30) {
            return;
        }
        if let Some(record) = self.oracle_control_record.as_mut() {
            record.clear_rotor_pulse();
        }
    }

    fn consume_control_latch_one_shots(&mut self, from_latch: bool) {
        if from_latch {
            if let Some(record) = self.oracle_control_record.as_mut() {
                self.control_pulses_delivered |= record.consume_latch_one_shots();
            }
        }
    }

    /// Run periodic end-of-tick consumers whose cadence is part of the
    /// oracle object-behavior phase.
    fn run_end_of_tick_periodic_consumers(&mut self) {
        // Byte-decoded periodic consumer (decode-rngconsumer findings): the
        // Oracle WAYP scanning is part of the object-behavior phase. It runs
        // after the 32-tick trigger/reindex branch so the static waypoint
        // grid and object positions used here are the current oracle-table
        // state rather than pre-evaluation leftovers.
        self.update_waypoint_latches();

        // Byte scan of the oracle shows no periodic master-RNG consumer at
        // mission-tick % 32 == 24: caller 0x0045c389 is the WING weave-roll
        // draw inside the per-object behavior tick (0045c389 call
        // 00450876), already consumed by the aircraft decision path. The
        // earlier bare periodic advance was a misattribution and is removed.
    }

    /// Integrate live objects in ascending oracle object order and collect
    /// their deferred ordnance, destruction, sound, and effect events.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn integrate_object_phase(
        &mut self,
        inputs: &SimInputs,
        oracle_input: Option<crate::replay::OracleControlFrame>,
        player_id: Option<ObjectId>,
        has_flight: bool,
        wind_x: i32,
        wind_z: i32,
        trigger_events: u32,
        trigger_held: bool,
        stores_toggle: bool,
        freeze_to_dynamic_slots: bool,
        collision_snapshot: &[(
            u32,
            i64,
            i64,
            i64,
            crate::object::Behavior,
            u32,
        )],
        ordnance_type_profiles: &std::collections::HashMap<u32, CollisionProfile>,
        owner_target_links: &std::collections::HashMap<u32, i64>,
        player_scan_done: &[u32],
    ) -> ObjectPhaseEvents {
        let mut events = ObjectPhaseEvents {
            projectile_hits: Vec::new(),
            ground_impacts: Vec::new(),
            blast_pulses: Vec::new(),
            smoke_spawns: Vec::new(),
            scan_point_ctors: Vec::new(),
            owned_effect_spawns: Vec::new(),
            positional_sounds: Vec::new(),
            retired_object_indices: Vec::new(),
        };
        // PUFF/CPUF children spawned at their interleave positions inside
        // the batched aircraft phase join the same deferred channel as the
        // in-scan smoke spawns.
        events
            .smoke_spawns
            .append(&mut self.pending_puff_spawns);
        let collisions_enabled = self.collisions_enabled;
        let mission_ended = self.mission_ended;
        let player_vehicle = self.player_vehicle;
        let wind_direction = self.wind.direction;
        let wind_strength = self.wind.strength;
        let land_effect_kind = crate::weapons::EffectKind::land_for_theater(self.player_theater);
        // The oracle scans its fixed object table ascending by slot. Index
        // iteration (rather than a borrow-held iterator) is semantic here:
        // constructors invoked by a behavior insert immediately, and objects
        // inserted into later slots are reached later in this same pass.
        let ledger_active = cg_mission::rng_ledger::rng_ledger_enabled();
        for object_index in 0..self.objects.len() as u32 {
            if freeze_to_dynamic_slots && object_index >= 10 {
                // Freeze Time reproduces the oracle's truncated behavior-vector
                // loop: only slots 0..10 are invoked while the countdown runs.
                continue;
            }
            let mut bullet_impact_effect = None;
            let is_player = player_id.map(|object_id| object_id.index) == Some(object_index);
            if player_scan_done.contains(&object_index) {
                // This player object's scan turn already ran ahead of the
                // batched ground/aircraft AI phases so its shared-RNG draws
                // precede later-slot NPC draws in oracle order. Multiplayer
                // steps one turn per active slot, so the done list can hold
                // several player indices.
                continue;
            }
            // Player fire processing begins at the player object's scan
            // position, before the host's monolithic caseD integration arm.
            // The snapshot preserves the pre-integration launcher lanes that
            // oracle projectile constructors consume. Constructor completion
            // is deferred only to the fire-gate point below - still inside
            // this same object's turn, never outside the ascending scan.
            let pre_integration_player = if is_player {
                self.objects.get_index(object_index).cloned()
            } else {
                None
            };
            if is_player && ledger_active {
                cg_mission::rng_ledger::rng_ledger_set_object(i64::from(object_index));
            }
            // Occupancy/generation at this slot's turn start. A behavior (or
            // the BULL impact retire below) that zeroes the low flags byte
            // during this turn is the oracle's kill-self edge; recording it
            // here preserves its position in the tick's lifecycle stream.
            let pre_turn_slot = self
                .objects
                .get_index(object_index)
                .map(|object| (object.has_live_flags_byte(), object.generation));
            // The oracle `0044fccd` neighbor scan reads live victim flag
            // and position lanes: slots earlier in this ascending pass
            // have already moved or retired this tick. Capture the arena
            // rows at this slot's turn - before the mutable borrow below -
            // so the TOSS debris and STGR mid-flight/terminal scans see
            // exactly the lanes the oracle would.
            let scan_live_rows = if self.objects.get_index(object_index).is_some_and(|object| {
                matches!(
                    object.behavior,
                    crate::object::Behavior::Debris | crate::object::Behavior::Stinger
                )
            }) {
                self.objects.neighbor_scan_rows()
            } else {
                Vec::new()
            };
            let player_projectile_spawn = if is_player {
                self.process_player_weapon_fire(
                    trigger_events,
                    trigger_held,
                    stores_toggle,
                    player_id,
                    pre_integration_player.as_ref(),
                    collision_snapshot,
                )
            } else {
                None
            };
            // Guided-missile target lanes are read live by the oracle body
            // (004a8f0e/004a92eb read 43f2e0/4412e0/432e0/4452e0 at the
            // target index directly): a lower-slot target has already moved
            // this pass when the missile's turn runs. Capture the linked
            // target's row now - before the mutable borrow below - so the
            // guidance block sees the same lanes.
            let missile_live_target = self
                .missile_states
                .get(&object_index)
                .and_then(|state| {
                    if state.own_target >= 0 {
                        self.objects.get_index(state.own_target as u32).map(|target_object| {
                            (state.own_target as u32, target_object.x, target_object.z, target_object.alt, target_object.behavior, target_object.flags)
                        })
                    } else {
                        None
                    }
                });
            // Beam-riding missiles read only their launcher's live attitude
            // and virtual designator lanes. The terrain probe runs from the
            // launcher upper/designator endpoint to the missile body; when it
            // is interrupted the round coasts rather than steering through
            // terrain. No target object participates in this capture.
            let beam_launcher = self
                .missile_states
                .get(&object_index)
                .and_then(|state| {
                    if !state.beam_rider || state.owner < 0 {
                        return None;
                    }
                    let launcher_index = state.owner as u32;
                    let launcher = self.objects.get_index(launcher_index)?;
                    let missile_object = self.objects.get_index(object_index)?;
                    if !launcher.alive || !launcher.has_live_flags_byte() {
                        return None;
                    }
                    let launcher_upper = self
                        .collision_profile_at(launcher_index, launcher)
                        .upper_extent;
                    let los_clear = self.line_of_sight_clear(
                        launcher.x,
                        launcher.alt + launcher_upper,
                        launcher.z,
                        missile_object.x,
                        missile_object.alt,
                        missile_object.z,
                    );
                    // Beam origin. The physical designator on a ground
                    // vehicle is the turret sight seated with the gun, but
                    // the object origin is the hull terrain-contact point:
                    // a beam started there lies in the dirt, and a missile
                    // converging onto it ploughs the ground short of any
                    // target. Re-running the muzzle chain seats the beam at
                    // the barrel exactly the way the discharge does - the
                    // barrel tip is displaced along the beam direction
                    // itself, so the line is the sightline and only the
                    // vertical seating matters. Aircraft keep the hull
                    // origin, which already sits with the airframe.
                    let mut beam_origin = (launcher.x, launcher.z, launcher.alt);
                    if self.is_player_slot(launcher_index) {
                        if let crate::vehicle::PlayerPlatform::Ground(profile) = self.player_platform {
                            if profile.turret.is_some() {
                                let launcher_key = object_key(launcher_index, launcher.generation);
                                if let Some(ai_state) = self.ground_ai.get(&launcher_key) {
                                    beam_origin = self.ground_muzzle_position(
                                        launcher_index,
                                        launcher,
                                        ai_state,
                                        crate::sim::ground::GroundWeapon::Gun3,
                                    );
                                }
                            }
                        }
                    }
                    Some((
                        ordnance::BeamLauncherState {
                            x: beam_origin.0,
                            z: beam_origin.1,
                            alt: beam_origin.2,
                            pitch: launcher.pitch,
                            yaw: launcher.yaw,
                            beam_pitch_offset: launcher.dynamics.beam_pitch_offset,
                            beam_yaw_offset: launcher.dynamics.beam_yaw_offset,
                        },
                        los_clear,
                    ))
                });
            // Enhanced-rocket launch locks resolve the (index, generation)
            // identity captured at fire time against the live arena at this
            // slot's turn - the same live-lane read the Stinger target link
            // uses, so a lower-slot target reports post-move state. A
            // vacant, generation-mismatched (reused), or untargetable
            // occupant yields no row: the rocket flies ballistically and
            // never reacquires. Stock mode leaves the map empty.
            let rocket_live_target = if self.rocket_guidance.is_empty() {
                None
            } else {
                self.objects.get_index(object_index).and_then(|object| {
                    if object.behavior != crate::object::Behavior::Projectile {
                        None
                    } else {
                        self.rocket_guidance
                            .get(&object_key(object_index, object.generation))
                            .and_then(|target| {
                                self.objects.get_index(target.index).and_then(|target_object| {
                                    (target_object.generation == target.generation && target_object.has_scan_identity()).then(|| {
                                        (
                                            target.index,
                                            target_object.x,
                                            target_object.z,
                                            target_object.alt,
                                            target_object.behavior,
                                            target_object.flags,
                                            target_object.vx,
                                            target_object.vz,
                                            target_object.vy,
                                        )
                                    })
                                })
                            })
                    }
                })
            };
            let mut case_d_overlap_entry = None;
            {
                let Some(object) = self.objects.get_mut_index(object_index) else {
                    continue;
                };
                if !object.has_live_flags_byte() {
                    continue;
                }
                if ledger_active {
                    cg_mission::rng_ledger::rng_ledger_set_object(i64::from(object_index));
                }
                // Field-level split for the behavior call: every borrow is
                // scoped to this object behavior so constructor completion can
                // run immediately afterward at the same ascending-scan index.
                let flight = &self.flight;
                let enhanced_rockets = self.enhanced_rockets;
                let missile_states = &mut self.missile_states;
                let launcher_missile_links = &mut self.launcher_missile_links;
                let retired_missile_states = &mut self.retired_missile_states;
                let ordnance_owners = &self.ordnance_owners;
                let ordnance_payloads = &self.ordnance_payloads;
                let neighbor_xsort_entries = &self.neighbor_xsort_entries;
                let neighbor_xsort_ranks = &self.neighbor_xsort_ranks;
                let control_record = self.oracle_control_record.as_mut();
                let ground_contact_height = self.ground_contact_height.as_deref();
                // The oracle has a single master RNG stream: the wind update
                // already consumed it above, and each airframe's turbulence/noise
                // draws now continue the same stream in object-update order.
                let wind_rng = &mut self.wind.rng;
                let npc_aircraft_integrated = !is_player
                    && self
                        .helicopter_ai
                        .contains_key(&object_key(object_index, object.generation));
                match object.behavior {
                    crate::object::Behavior::Effect => ordnance::tick_effect_object(
                        object,
                        object_index,
                        ordnance_owners,
                        self.tick,
                        self.wind.vector_x,
                        flight,
                        land_effect_kind,
                        wind_rng,
                        &mut events.blast_pulses,
                        &mut events.smoke_spawns,
                        &mut events.owned_effect_spawns,
                        &mut events.positional_sounds,
                        &mut self.effect_frame_lane,
                        &mut self.effect_role_lane,
                        &mut self.fire_life_lane,
                    ),
                    crate::object::Behavior::Bullet => ordnance::tick_bullet_object(
                        object,
                        object_index,
                        collision_snapshot,
                        ordnance_owners,
                        ordnance_payloads,
                        ordnance_type_profiles,
                        flight,
                        &mut events.projectile_hits,
                        &mut bullet_impact_effect,
                    ),
                    crate::object::Behavior::Projectile => ordnance::tick_projectile_object(
                        object,
                        object_index,
                        collision_snapshot,
                        ordnance_owners,
                        ordnance_payloads,
                        ordnance_type_profiles,
                        flight,
                        enhanced_rockets,
                        rocket_live_target,
                        &mut events.projectile_hits,
                        &mut events.ground_impacts,
                        &mut events.smoke_spawns,
                        &mut events.scan_point_ctors,
                    ),
                    crate::object::Behavior::Hellfire => ordnance::tick_hellfire_object(
                        object,
                        object_index,
                        collision_snapshot,
                        owner_target_links,
                        ordnance_payloads,
                        beam_launcher,
                        &mut *missile_states,
                        &mut *launcher_missile_links,
                        &mut *retired_missile_states,
                        ordnance_type_profiles,
                        flight,
                        &mut events.projectile_hits,
                        &mut events.ground_impacts,
                        &mut events.scan_point_ctors,
                    ),
                    crate::object::Behavior::Stinger => ordnance::tick_stinger_object(
                        object,
                        object_index,
                        collision_snapshot,
                        missile_live_target,
                        &scan_live_rows,
                        &mut *missile_states,
                        &mut *launcher_missile_links,
                        &mut *retired_missile_states,
                        ordnance_type_profiles,
                        ordnance_payloads,
                        flight,
                        &mut events.projectile_hits,
                        &mut events.ground_impacts,
                        &mut events.smoke_spawns,
                        &mut events.scan_point_ctors,
                    ),
                    crate::object::Behavior::Debris => destruction::tick_debris_object(
                        object,
                        object_index,
                        flight,
                        wind_rng,
                        &mut events.smoke_spawns,
                        &scan_live_rows,
                        ordnance_type_profiles,
                        ordnance_owners,
                        neighbor_xsort_entries,
                        neighbor_xsort_ranks,
                        &mut events.projectile_hits,
                    ),
                    crate::object::Behavior::Windsock => {
                        // SOCK move tick (attach-verbs spec §9): yaw chases wind
                        // direction by 1/64 of the wrapping angular error. The
                        // first fabric joint spring-chases its gust target by
                        // 1/32; `rotor` is this object's otherwise-unused
                        // per-instance angular channel and holds joint1 in the
                        // independent representation. Joints two and three are
                        // assigned the same machine-exact gust function every
                        // tick; their per-object articulation lanes alias the
                        // dynamics descent and yaw_rate slots here.
                        if object.hull > 0 {
                            object.yaw = cg_mission::sock_yaw_step(object.yaw, wind_direction);
                            object.rotor = cg_mission::sock_joint1_step(object.rotor as u32, wind_strength) as i64;
                            let joint23 = cg_mission::sock_joint23(wind_strength) as i32;
                            object.dynamics.descent = joint23;
                            object.dynamics.yaw_rate = joint23;
                        }
                    }
                    crate::object::Behavior::Helicopter | crate::object::Behavior::FixedWing
                        if npc_aircraft_integrated =>
                    {
                        // The NPC airframe's decision/integration pair already
                        // ran in the batched aircraft phase. In particular it
                        // must not enter the player control mapper, the caseD
                        // airframe integrator, or the generic x/z velocity
                        // arm - the oracle integrates its position exactly
                        // once inside the object's own behavior vector.
                    }
                    crate::object::Behavior::Helicopter if has_flight => {
                        // caseD-entry lanes: the object-collision query runs
                        // inside the same tick before position integration.
                        let case_d_entry = (object.x, object.z, object.alt);
                        let case_d_upper_extent = ordnance_type_profiles
                            .get(&object_index)
                            .map(|profile| profile.upper_extent)
                            .unwrap_or_else(|| CollisionProfile::fallback(object.behavior).upper_extent);
                        aircraft::integrate_helicopter_object_arm(
                            object,
                            is_player,
                            flight.as_ref().unwrap(),
                            inputs.flight,
                            inputs.altitude_lock,
                            oracle_input,
                            inputs.gear_toggle,
                            inputs.rotor_toggle,
                            self.tick,
                            collisions_enabled,
                            wind_x,
                            wind_z,
                            wind_rng,
                            mission_ended,
                            if is_player { control_record } else { None },
                            ground_contact_height,
                            case_d_upper_extent,
                            // Player lanes run `run_player_object_scan_turn`
                            // ahead of this pass and are excluded from it;
                            // caseD NPC hulls are never scan subjects.
                            None,
                            &player_vehicle,
                        );
                        // Parked NPC hulls skip the airframe integrator and
                        // therefore never reach the collision query.
                        if collisions_enabled
                            && (is_player
                                || object.dynamics.rotor_moving
                                || object.dynamics.rotor_rail != 0)
                        {
                            case_d_overlap_entry = Some(case_d_entry);
                        }
                    }
                    crate::object::Behavior::Vehicle => {
                        // The TRCK/TRAC/GUN chassis bodies write x/z
                        // directly inside `update_ground_ai` (oracle
                        // 0045e048/0045e476 add the integrated displacement
                        // to the position lanes themselves). vx/vz are
                        // state lanes, not an input to a second generic
                        // integrator - the fallthrough arm must not run.
                    }
                    crate::object::Behavior::Structure => {
                        // The PUFF/CPUF ambient scatter emitters run their
                        // move verb (oracle 0043915c/00439229) at the
                        // object's own slot position - its
                        // spawn_scatter_object draw at 004a89db must be
                        // consumed here to keep shared-stream order. All
                        // other structure verbs are no-ops in this body.
                        Self::tick_puff_emitter_verb(
                            object,
                            object_index,
                            self.tick,
                            wind_rng,
                            &mut self.destruction,
                            &mut self.scan_processed_destruction,
                            &mut events.smoke_spawns,
                        );
                        object.x = wrapped_position_add(object.x, object.vx);
                        object.z = wrapped_position_add(object.z, object.vz);
                    }
                    _ => {
                        object.x = wrapped_position_add(object.x, object.vx);
                        object.z = wrapped_position_add(object.z, object.vz);
                    }
                }
            }
            // Smoke/effect constructors run inside the emitting object's
            // behavior call in the oracle: the child claims a table slot at
            // this scan position, so a slot freed by a higher-slot death
            // later in this pass is not yet vacant. The ascending pass
            // itself reaches children landing above this slot.
            self.insert_scan_point_effect_spawns(
                object_index,
                &mut events.smoke_spawns,
                &mut events.owned_effect_spawns,
                &mut events.scan_point_ctors,
            );
            if let Some((entry_x, entry_z, entry_alt)) = case_d_overlap_entry {
                if let Some(subject) = self.objects.get_index(object_index) {
                    if let Some(clearance) = self.case_d_overlap_clearance(
                        object_index,
                        subject,
                        entry_x,
                        entry_z,
                        entry_alt,
                        collision_snapshot,
                    ) {
                        if let Some(object) = self.objects.get_mut_index(object_index) {
                            object.dynamics.agl = clearance as i32;
                        }
                    }
                }
            }
            if is_player {
                // Oracle PLYR weapon dispatch is part of this object's tick
                // vector, not a pre/post-scan batch. Constructor completion
                // claims slots while lower-slot behavior has already run and
                // higher-slot behavior is still pending in this same pass.
                // The RNG ledger object stamp remains `object_index` across this call.
                self.insert_player_projectile_at_scan_point(
                    player_id,
                    player_projectile_spawn,
                    collision_snapshot,
                );
            }
            if let Some((x, z, alt)) = bullet_impact_effect {
                // BULL impact ordering at `004a8d49`/`004a8dd8`: construct
                // the type-8 effect while the projectile still occupies its
                // slot, then retire the projectile. This ordering is what
                // permits the next constructor - not this effect - to reuse
                // the retired projectile slot.
                // Constructor 004a8693 enters the same 004a863a tail as the
                // template constructor: it writes the roll and flipbook
                // lanes but not pitch, yaw, or the velocity lanes, so the
                // allocated slot keeps the previous occupant's residue for
                // those (zero on a virgin slot).
                let mut effect = ordnance::bullet_impact_effect_object(x, z, alt);
                if let Some((pitch, yaw, _roll, rotor, vx, vz, vy, _hull)) =
                    self.previous_dynamic_slot_lanes()
                {
                    effect.pitch = pitch;
                    effect.yaw = yaw;
                    effect.rotor = rotor;
                    effect.vx = vx;
                    effect.vz = vz;
                    effect.vy = vy;
                }
                if let Some(id) = self.objects.try_spawn(effect) {
                    self.effect_frame_lane.insert(id.index, 0);
                }
                if let Some(object) = self.objects.get_mut_index(object_index) {
                    object.retire_kill_self();
                }
            }
            // Oracle `004aa0fd`: the hit/ground-impact damage and victim
            // feedback tail runs inside the emitting object's own turn -
            // the RNG ledger interleaves its draws per emitter rather than
            // as a post-pass batch. For the BULL path this sits after the
            // `004a8d49` effect spawn, matching the oracle's order.
            self.resolve_scan_point_ordnance_tails(
                object_index,
                &mut events.projectile_hits,
                &mut events.ground_impacts,
            );
            // Oracle kill-self helper 004aa0ba writes `byte [edi+0x4452e0],0`
            // at the end of the dying object's own behavior call - after the
            // constructors it queued have claimed their slots while the byte
            // was still set, so a dying slot is never a claim target for its
            // own children. Objects whose arms marked `alive = false` as a
            // pending retire get that byte clear here when their queued tail
            // did not already clear it; the slot only becomes vacant for
            // constructors queued by LATER scan slots. The pending marker is
            // produced only by ordnance/debris hit arms - for other
            // behaviors `alive = false` is inactive host lifetime, whose
            // flags byte the scan still reads (no prefilter; the death path
            // retemplates the classification bits itself).
            if let Some(object) = self.objects.get_mut_index(object_index) {
                if !object.alive
                    && object.has_live_flags_byte()
                    && matches!(
                        object.behavior,
                        crate::object::Behavior::Debris
                            | crate::object::Behavior::Projectile
                            | crate::object::Behavior::Hellfire
                            | crate::object::Behavior::Stinger
                    )
                {
                    object.flags &= !object_flags::FLAGS_BYTE;
                }
            }
            if let Some((was_live, pre_generation)) = pre_turn_slot {
                if was_live {
                    if let Some(now) = self.objects.get_index(object_index) {
                        // The oracle retire breakpoint lives inside the
                        // BULL impact path; effect TTL deactivation clears
                        // the activity byte without producing an event.
                        if !now.has_live_flags_byte()
                            && now.generation == pre_generation
                            && now.behavior != crate::object::Behavior::Effect
                        {
                            self.objects.record_lifecycle_retirement(object_index);
                            events.retired_object_indices.push(object_index);
                            // A dead rocket's launch lock dies with it; the
                            // (index, generation) key can never resolve again.
                            self.rocket_guidance.remove(&object_key(object_index, pre_generation));
                        }
                    }
                }
            }
        }
        if ledger_active {
            cg_mission::rng_ledger::rng_ledger_set_object(-1);
        }
        events
    }

    /// One locked tick. Ordering: triggers evaluate against the world as
    /// it stands, their effects apply, then objects integrate.
    pub fn step(&mut self, inputs: &SimInputs) {
        // Shared-RNG consumer ledger: stamp the tick attributed to every
        // master-stream draw inside this step. The oracle increments its
        // mission tick at the top of the frame before the object phase, so
        // the first integration step is oracle tick 1 while `self.tick` is
        // still 0 - stamp the oracle-equivalent tick (`self.tick + 1`), the
        // same convention `advance_environment_and_signature_state` and the
        // end-of-tick periodic consumers already use. Gated so the ledger is
        // zero-cost when disabled.
        if cg_mission::rng_ledger::rng_ledger_enabled() {
            cg_mission::rng_ledger::rng_ledger_set_tick(self.tick + 1);
        }
        let control_input = self.decode_tick_control_input(inputs);
        // Occupancy mask at tick start for the end-of-tick retirement sweep:
        // kill-self edges produced outside the ascending object scan still
        // need a was-live baseline to distinguish retirement from slots that
        // were already vacant.
        let live_at_tick_start: Vec<bool> = (0..self.objects.len() as u32)
            .map(|index| {
                self.objects
                    .get_index(index)
                    .map(|object| object.has_live_flags_byte())
                    .unwrap_or(false)
            })
            .collect();
        // WING reads the leader's packed control-record byte, not the
        // post-processed collective output. Packed replay/latch bytes are
        // already in oracle form. Semantic input is a lever, and every
        // input-layer transform preserves its zero/nonzero distinction,
        // which is the only predicate the oracle gate uses.
        self.leader_collective_control_byte = control_input
            .oracle
            .map(|frame| frame.bytes[3])
            .unwrap_or_else(|| ((inputs.flight.collective / 4).clamp(0, 255)) as u8);
        let (wind_x, wind_z) = self.advance_environment_and_signature_state();
        self.ensure_group_population_census();
        // caseD's hp>0 arm owns the whole targeting/fire-control path; a
        // dead airframe skips it until the contact morph. The servo chase
        // (LAB_004ab393) is in the shared tail and still runs.
        let player_alive = self.player.map_or(true, |player| {
            self.objects
                .get_index(player.index)
                .map(|object| object.hull > 0)
                .unwrap_or(false)
        });
        if player_alive {
            self.update_targeting_before_weapon_fire(
                inputs,
                control_input.oracle,
                control_input.target_scan_events,
                control_input.target_break,
                true,
            );
        } else {
            self.update_cannon_fire_control(false);
        }
        // DAT_00449b34 is the freeze-time lane: in the oracle it is a
        // countdown decremented at object-phase entry, with only a nonzero
        // post-decrement value selecting the truncated first-ten-slot
        // behavior loop. DELIBERATE HOST DIVERGENCE: the decrement is
        // removed, so the lane is a binary state - nonzero forever once the
        // cheat activates it, zero when the host cancels. The oracle's
        // 0xe10 (~60 s) expiry does not exist in this engine; the cheat
        // menu owns the off edge. Non-cheat play is bit-identical because
        // the lane is zero throughout.
        let freeze_to_dynamic_slots = self.universe_freeze_countdown != 0;
        if !freeze_to_dynamic_slots {
            self.evaluate_triggers_and_reindex_if_due();
        }
        // WING objects consume command 0x0c in the object-behavior phase,
        // after this tick's trigger evaluation. The resulting consume-once
        // event is therefore visible no earlier than the next 32-tick scan.
        self.service_wingman_mailbox();

        // object integration. Helicopters run the flight model when
        // services are present - the player object consumes this tick's
        // inputs; AI helicopters will consume their behavior outputs.
        // Everything else integrates velocities directly.
        let player_id = self.player;
        let has_flight = self.flight.is_some();
        let (collision_snapshot, ordnance_type_profiles) =
            self.prepare_object_phase_ordnance_scans();
        self.refresh_neighbor_xsort(&collision_snapshot);
        // Oracle `sim_frame_step` runs a single ascending object scan in
        // which the PLYR slot's weapon dispatch and caseD airframe
        // integration precede every later slot's behavior - including the
        // shared master-RNG draws those behaviors consume. The batched
        // ground/aircraft AI phases below stand in for those later slots,
        // so the player turn is hoisted ahead of them to preserve the
        // oracle shared-RNG draw order; the object pass skips it. The
        // scan-position destruction dedupe window opens here - the set
        // must live across the whole scan, not just the aircraft pass.
        self.scan_processed_destruction.clear();
        if let Some(player_id) = player_id {
            self.run_player_object_scan_turn(
                player_id,
                inputs,
                control_input.oracle,
                control_input.trigger_events,
                control_input.trigger_held,
                control_input.stores_toggle,
                has_flight,
                wind_x,
                wind_z,
                &collision_snapshot,
            );
        }
        // Composite ground verbs run their oracle tick entries in the object
        // phase: weapon/turret helper first, TRCK/TRAC chassis second.
        self.update_ground_ai(&collision_snapshot, freeze_to_dynamic_slots);
        self.update_aircraft_ai(&collision_snapshot, wind_x, wind_z, freeze_to_dynamic_slots);
        let player_target_index = self.current_target.map(|target| target.index);
        let player_index = player_id.map(|object_id| object_id.index);
        let player_done: &[u32] = match &player_index {
            Some(index) => std::slice::from_ref(index),
            None => &[],
        };
        let owner_target_links = self.collect_owner_target_links(player_index, player_target_index);
        let events = self.integrate_object_phase(
            inputs,
            control_input.oracle,
            player_id,
            has_flight,
            wind_x,
            wind_z,
            control_input.trigger_events,
            control_input.trigger_held,
            control_input.stores_toggle,
            freeze_to_dynamic_slots,
            &collision_snapshot,
            &ordnance_type_profiles,
            &owner_target_links,
            player_done,
        );
        // caseD dispatches cheat tag 4 during this object pass. Its 0xe10
        // write is therefore invisible to the object-entry gate above on the
        // command frame and first participates in the next frame's gate.
        if self.universe_freeze_pending {
            self.universe_freeze_pending = false;
            self.universe_freeze_countdown = UNIVERSE_FREEZE_TICKS;
        }
        let collisions_enabled = self.collisions_enabled;
        self.resolve_helicopter_object_collisions(
            player_id,
            control_input.oracle,
            None,
            collisions_enabled,
        );

        // The caseD signature rewrite uses values sampled by the airframe
        // integrator at the oracle's pre-position-integration terrain probe
        // (notably dynamics.agl), even though the host's monolithic object
        // phase reaches this point after integration. Scans consume the
        // resulting dword on subsequent ticks exactly as they consume the
        // oracle array entry.
        self.update_player_case_d_detection_radius();

        self.insert_deferred_ordnance_and_effects(
            events.smoke_spawns,
            events.owned_effect_spawns,
            events.scan_point_ctors,
            events.positional_sounds,
        );
        self.resolve_projectile_hits(events.projectile_hits);
        self.resolve_ground_impacts(events.ground_impacts);
        self.resolve_blast_pulses(events.blast_pulses);
        self.process_destruction();
        self.apply_player_death_state_if_needed();
        self.consume_control_latch_one_shots(control_input.from_latch);
        self.run_end_of_tick_periodic_consumers();
        self.record_post_scan_object_retirements(
            &live_at_tick_start,
            &events.retired_object_indices,
        );
        // The control-record quanta byte mirrors the post-drain accumulator
        // state the oracle consumers left in DAT_0046ed84 this tick.
        self.sync_oracle_control_record_quanta();
        self.sync_oracle_control_record_actuator_bits();
        self.decrement_music_scan_timers();
        self.tick += 1;
    }

    /// Deterministic multiplayer step: advance the shared simulation one tick
    /// with one packed `[u8; 8]` oracle control record per active player
    /// slot. `slot_controls[i]` is slot `i`'s record for this tick - the
    /// host feeds each lane the agreed input sequence, so the epoch `Sim`
    /// and any journal replay evolve identically and `digest()` stays
    /// comparable across processes.
    ///
    /// The orchestration mirrors `step`: each slot's packed record drives
    /// its own object slot's targeting, weapon dispatch, and caseD airframe
    /// integration in ascending slot order, with the shared wind/trigger/
    /// AI/destruction phases running once per tick in the same positions.
    /// Per-lane state is swapped into `self`'s per-player workspace for
    /// each slot's turn and restored afterward; between ticks `self.player`
    /// and the workspace fields hold the local (`local_player_slot`) lane
    /// so HUD/camera/presentation code is unchanged.
    ///
    /// `init_player_slots` must run before the first call. `step` remains
    /// the single-player/replay path; `step_multiplayer` with exactly one
    /// slot exercises the same airframe code but is not byte-contracted to
    /// produce the single-player digest (the digest schema itself differs:
    /// lane state is hashed per slot rather than from the workspace).
    pub fn step_multiplayer(&mut self, slot_controls: &[[u8; 8]]) {
        assert!(
            !self.player_slots.is_empty(),
            "init_player_slots must run before step_multiplayer"
        );
        let count = self.player_slots.len().min(slot_controls.len());
        assert!(count >= 1, "step_multiplayer requires at least one control record");
        if cg_mission::rng_ledger::rng_ledger_enabled() {
            cg_mission::rng_ledger::rng_ledger_set_tick(self.tick + 1);
        }
        self.rearm_service_pulse = false;
        self.landing_cue = None;
        for cue in &mut self.player_landing_cues {
            *cue = None;
        }
        for pulse in &mut self.player_rearm_service_pulses {
            *pulse = false;
        }
        self.replay_command = None;
        self.unsupported_replay_command = None;
        let live_at_tick_start: Vec<bool> = (0..self.objects.len() as u32)
            .map(|index| {
                self.objects
                    .get_index(index)
                    .map(|object| object.has_live_flags_byte())
                    .unwrap_or(false)
            })
            .collect();
        // WING's leader gate reads the slot-0 player's packed collective
        // byte - same zero/nonzero predicate single-player derives.
        self.leader_collective_control_byte = slot_controls.first().map(|record| record[3]).unwrap_or(0);
        // Wind advances once for the object phase; per-slot signature cells
        // decay inside each lane's turn below (oracle per-object cadence).
        self.wind.update(self.tick + 1, &self.wind_segments);
        let (wind_x, wind_z) = (self.wind.vector_x, self.wind.vector_z);
        self.ensure_group_population_census();
        let frames: Vec<crate::replay::OracleControlFrame> = slot_controls[..count]
            .iter()
            .map(|bytes| crate::replay::OracleControlFrame::new(*bytes))
            .collect();
        let neutral_inputs = SimInputs::default();
        // Per-slot input pass, ascending slot order: install the lane,
        // merge this tick's generation into that lane's persistent oracle
        // control latch, dispatch special commands, decay that slot's
        // signature cells, and run its targeting update. The latch merge is
        // required for actuator semantics: rotor bit 0x02 is a held enable
        // that must survive later continuous-only generations until the rail
        // reaches an endpoint. Quanta remain this generation's exact edge
        // counts; the single-player accumulator path is not used here.
        // The shared paint-timer sweep runs once (first lane), matching the
        // oracle's single per-object-table cadence.
        let mut effective_frames: Vec<crate::replay::OracleControlFrame> = Vec::with_capacity(count);
        for (slot_index, frame) in frames.iter().enumerate() {
            let saved = self.capture_player_lane();
            self.install_player_lane(&self.player_slots[slot_index].clone());
            let mut effective = self.oracle_control_record.unwrap_or_else(|| {
                crate::replay::OracleControlFrame::new([0, 0, 0, 0, 0, 0, 2, 0])
            });
            effective.merge_control_frame(frame);
            effective.bytes[4] = frame.bytes[4];
            self.oracle_control_record = Some(effective);
            effective_frames.push(effective);
            if let Some(command) = effective.special_command() {
                self.replay_command = Some(command);
                if command.tag == crate::replay::OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET {
                    if let Some(player) = self.player.and_then(|id| self.objects.get_mut(id)) {
                        player.dynamics.external_altitude_target = command.parameter as i32;
                    }
                } else if command.tag == crate::replay::OracleControlFrame::COMMAND_WINGMAN_ORDER {
                    self.post_wingman_order(command.parameter);
                } else if command.tag == crate::replay::OracleControlFrame::COMMAND_SIGNATURE_SUPPRESSION {
                    self.signature_suppression_pending = true;
                } else if command.tag == crate::replay::OracleControlFrame::COMMAND_END_MISSION {
                    self.note_end_mission_command();
                } else {
                    self.unsupported_replay_command = Some(command);
                }
            }
            self.decay_player_signature_cells();
            // Same caseD hp>0 gate as the single-player path: a dead
            // slot's verb runs the `hp<=0` head, not this live path.
            let player_alive = self.player.map_or(true, |player| {
                self.objects
                    .get_index(player.index)
                    .map(|object| object.hull > 0)
                    .unwrap_or(false)
            });
            if player_alive {
                self.update_targeting_before_weapon_fire(
                    &neutral_inputs,
                    Some(effective),
                    effective.target_scan_quanta(),
                    effective.target_break(),
                    slot_index == 0,
                );
            } else {
                self.update_cannon_fire_control(false);
            }
            self.player_slots[slot_index] = self.capture_player_lane();
            self.install_player_lane(&saved);
        }
        // Shared mid-tick phases in their single-player positions. The
        // freeze lane is the binary host state described at the single-
        // player gate above - oracle decay deliberately removed.
        let freeze_to_dynamic_slots = self.universe_freeze_countdown != 0;
        if !freeze_to_dynamic_slots {
            self.evaluate_triggers_and_reindex_if_due();
        }
        self.service_wingman_mailbox();
        let has_flight = self.flight.is_some();
        let (collision_snapshot, ordnance_type_profiles) = self.prepare_object_phase_ordnance_scans();
        self.refresh_neighbor_xsort(&collision_snapshot);
        // Per-slot scan turns, ascending slot order - each player object's
        // weapon dispatch and caseD integration precede the batched NPC
        // phases, preserving the oracle shared-RNG draw order. The
        // scan-position destruction dedupe window spans the whole scan.
        self.scan_processed_destruction.clear();
        let mut player_scan_done: Vec<u32> = Vec::with_capacity(count);
        for (slot_index, frame) in effective_frames.iter().enumerate() {
            let saved = self.capture_player_lane();
            self.install_player_lane(&self.player_slots[slot_index].clone());
            if let Some(player_id) = self.player {
                self.run_player_object_scan_turn(
                    player_id,
                    &neutral_inputs,
                    Some(*frame),
                    frame.fire_quanta(),
                    frame.trigger_held(),
                    frame.stores_pulse(),
                    has_flight,
                    wind_x,
                    wind_z,
                    &collision_snapshot,
                );
                player_scan_done.push(player_id.index);
            }
            // Match the single-player end-of-tick latch consumers for this
            // lane: gear/stores are one-shot actuator requests, targeting
            // one-shots clear, and the rotor enable clears only once its
            // rail is parked at an endpoint. The rotor bit itself remains
            // held while the rail traverses, which is what makes a later
            // rotor input reverse an already-spooled multiplayer airframe.
            if let Some(record) = self.oracle_control_record.as_mut() {
                record.consume_latch_one_shots();
            }
            self.sync_oracle_control_record_actuator_bits();
            self.player_slots[slot_index] = self.capture_player_lane();
            self.install_player_lane(&saved);
        }
        self.update_ground_ai(&collision_snapshot, freeze_to_dynamic_slots);
        self.update_aircraft_ai(&collision_snapshot, wind_x, wind_z, freeze_to_dynamic_slots);
        // Owner→current-target links for every player slot, so guided
        // ordnance launched by any pilot re-reads its own owner's lock.
        let mut owner_target_links = self.collect_owner_target_links(None, None);
        for lane in &self.player_slots {
            if let Some(id) = lane.object {
                owner_target_links.insert(
                    id.index,
                    lane.current_target.map(|target| target.index as i64).unwrap_or(-1),
                );
            }
        }
        let events = self.integrate_object_phase(
            &neutral_inputs,
            None,
            self.player,
            has_flight,
            wind_x,
            wind_z,
            0,
            false,
            false,
            freeze_to_dynamic_slots,
            &collision_snapshot,
            &ordnance_type_profiles,
            &owner_target_links,
            &player_scan_done,
        );
        if self.universe_freeze_pending {
            self.universe_freeze_pending = false;
            self.universe_freeze_countdown = UNIVERSE_FREEZE_TICKS;
        }
        let collisions_enabled = self.collisions_enabled;
        self.resolve_helicopter_object_collisions(
            self.player,
            None,
            Some(&effective_frames),
            collisions_enabled,
        );
        // Per-slot caseD signature rewrite - each player object gets its own
        // detection-radius entry from its lane's rails/timer/suppression.
        for slot_index in 0..count {
            let saved = self.capture_player_lane();
            self.install_player_lane(&self.player_slots[slot_index].clone());
            self.update_player_case_d_detection_radius();
            self.player_slots[slot_index] = self.capture_player_lane();
            self.install_player_lane(&saved);
        }
        // Restore the local lane so HUD/camera reads see the local pilot.
        if (self.local_player_slot as usize) < self.player_slots.len() {
            self.install_player_lane(&self.player_slots[self.local_player_slot as usize].clone());
        }
        self.insert_deferred_ordnance_and_effects(
            events.smoke_spawns,
            events.owned_effect_spawns,
            events.scan_point_ctors,
            events.positional_sounds,
        );
        self.resolve_projectile_hits(events.projectile_hits);
        self.resolve_ground_impacts(events.ground_impacts);
        self.resolve_blast_pulses(events.blast_pulses);
        self.process_destruction();
        self.apply_player_death_state_if_needed();
        self.run_end_of_tick_periodic_consumers();
        self.record_post_scan_object_retirements(
            &live_at_tick_start,
            &events.retired_object_indices,
        );
        self.decrement_music_scan_timers();
        self.tick += 1;
    }
}

impl Default for Sim {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;

