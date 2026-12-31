// Helicopter flight dynamics - the full vehicle physics body.
// Spec: `docs/specs/flight-model-spec.md` §8-§9.12, transcription-grade decode.
// Provenance: the oracle routine at 0x004aaaef, historically nicknamed
// "caseD" from the object-update jump table.
//
// Transcription discipline: arithmetic, ordering, sign conventions and
// even the wrapping multiplies are reproduced as decoded - NOT corrected
// into conventional aerodynamics. Spec-flagged uncertainties are marked
// at the transcription site.
//
// Control bytes: 0-2 signed, neutral 0; byte 3 collective 0..255 neutral
// 0x80. Byte 6: bit 1 engine run, bits 0x10/0x20/0x40 assists. Byte 7
// bit 8 selects the gentler drag shifts.

use crate::object::Object;
use cg_mission::{
    oracle_angle_degrees as degrees,
    position_units_for_feet as feet, signed_high_product, sine_table_product,
    unsigned_high_product,
};

/// Oracle sideslip drag at 004ac7d3..004ac80f. The multiply is signed
/// `imul`, only high32 participates, the dynamic SAR happens before
/// negation, and control byte 7 bit 8 selects shift 7 over the Easy shift 5.
/// The signed multiply is essential: an unsigned product turns negative
/// sideslip into a same-direction runaway force instead of drag.
#[inline]
fn sideslip_drag_force(sideslip_sin: i32, airspeed: i32, response_flags: i32) -> i32 {
    let drag_shift = if response_flags & 8 != 0 { 7 } else { 5 };
    (signed_high_product(sideslip_sin, airspeed) >> drag_shift).wrapping_neg()
}

/// Gravity/lift bias. Byte-level candidate -0x610 observed at the
/// predicted file offset 0xa71d8 in BOTH the CD executable and the
/// Win7-Fix copy (consistent dwords, data-section position). The
/// inference analysis favors -0x555 on hover-balance grounds. Neither
/// is fully proven - this is the byte-observed value, config-tunable.
pub const GRAVITY_BIAS: i32 = -1_552;

/// Terrain-contact classification consumed by the caseD centre probe.
/// `water` is the oracle packed-cell character test (`byte >= 0xf0`) at
/// the pre-integration object centre. `upper_extent` is the type-record
/// +0x9c vertical extent used by the oracle's full-submersion test.
#[derive(Debug, Clone, Copy)]
pub struct CaseDTerrainContact {
    pub water: bool,
    pub upper_extent: i64,
}

impl CaseDTerrainContact {
    /// Direct integrator users normally have no mission type record; the
    /// behavior-compatible helicopter fallback is twelve feet.
    pub const fn land() -> Self {
        Self {
            water: false,
            upper_extent: feet(12),
        }
    }

    pub const fn water(upper_extent: i64) -> Self {
        Self {
            water: true,
            upper_extent,
        }
    }
}

/// Object-collision response payload for the caseD airborne arm
/// (004ac4fb..004ac761). caseD's `call 0044fccd` sweep runs inside the
/// verb on the tick's entry lanes; when it reports a cylinder overlap
/// that is neither a deck seating nor an above-deck hover, the response
/// lands on the velocity lanes at 004ac73e - after the scan region and
/// BEFORE the LAB_004ac7d3 force adds and LAB_004ac947 position
/// integration - so the impulse is visible in the same tick's
/// integrated position. `Sim` produces this from its pre-arm scan;
/// the arm applies the subject-side half in place.
#[derive(Debug, Clone, Copy)]
pub struct CaseDObjectCollision {
    /// Scan victim slot - the caller applies the central-damage body on
    /// it after the arm returns, still inside the subject's own turn.
    pub victim_index: u32,
    /// Horizontal momentum pushback already scaled by the caller:
    /// `hi32((pen*2 or pen) >> 10, sin/cos(bearing))` through the oracle
    /// vector-angle result and the +0x4531b0/+0x4533b0 tables.
    pub push_x: i32,
    pub push_z: i32,
    /// Deep-overlap cadence gate: `pen >= victim radius/2` and master
    /// `tick & 3 == 0` (004ac6ba..004ac6ca). Fires the `FUN_0040db62`
    /// contact-report draw, the fixed −2 hull pulse, the `aa500`
    /// stability-channel drain, and the `0x88d80 = 0x1000000` yaw kick.
    pub damaging: bool,
    /// Scan ECX class channel drained from `aa500` on a damaging kick.
    pub scan_vclass: i32,
    /// Lobby-modified subject hull pulse (base 2).
    pub subject_pulse: i64,
}

/// Snapshot of one cannon mount's positional servo lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CannonServoState {
    pub elevation: i32,
    pub desired_elevation: i32,
    pub azimuth: i32,
    pub desired_azimuth: i32,
}

/// Beam-rider capability bit in `HelicopterDynamics::beam_flags`.
pub const BEAM_FLAG_CAPABLE: u8 = 1;
/// Live direct-lock bit in `HelicopterDynamics::beam_flags`.
pub const BEAM_FLAG_LOCK: u8 = 2;
/// Weak target-magnetism bit in `HelicopterDynamics::beam_flags`: the live
/// lock is inside one of the magnetism apertures and the beam is being
/// pulled toward the target at all.
pub const BEAM_FLAG_ASSIST: u8 = 4;
/// Full-snap bit in `HelicopterDynamics::beam_flags`: the live lock is
/// inside the inner snap aperture and the beam sits exactly on the target.
pub const BEAM_FLAG_SNAP: u8 = 8;

/// Per-object helicopter dynamics state - the oracle's parallel arrays
/// as owned state.
#[derive(Debug, Clone, Copy)]
pub struct HelicopterDynamics {
    /// aa8ed80 - rotor spool rail, 0..0x40000000.
    pub rotor_rail: i32,
    /// Rotor actuator is traversing. This is the persistent byte-6 mask
    /// 0x02 state; it is not a continuous engine-running input flag.
    pub rotor_moving: bool,
    /// Rail direction - spool-down path, driven by input state.
    pub rotor_reversing: bool,
    /// aa398 - rotor output: rail latched every 8 ticks, health-scaled.
    pub rotor_out: i32,
    /// aa84d80 - accumulated main-rotor angle consumed by HELO plot verbs.
    pub rotor_angle: u32,
    /// aa370 - effective collective 0..255.
    pub collective_eff: i32,
    /// aa438 - overtorque stress integrator.
    pub stress: i32,
    /// aa488 - main rotor health, init 10.
    pub rotor_health: i32,
    /// aa460 - engine/rear-system health, init 10 (pedal halving below 6).
    pub engine_health: i32,
    /// aa4b0 - forward/nose avionics system health, init 10. Front-sector
    /// weapon hits reduce this slot (damage-model spec §4.2); exact
    /// behavioural consequence beyond directional damage is open.
    pub avionics_health: i32,
    /// aa4d8 - armament/fire-control system health, init 10. Not reduced by
    /// the directional weapon-hit path (spec §4.2); stored for the damage
    /// page and contact damage sources.
    pub armament_health: i32,
    /// aa500 - stability/flight-control system health, init 10. Drives the
    /// airspeed-dependent attitude noise and the high-speed catastrophic
    /// hull loss (damage-model spec §6.3).
    pub stability_health: i32,
    /// aa528 - landing gear health, init 10. Hard landings add the negative
    /// hull_delta >> 1 to this slot (damage-model spec §5.2).
    pub gear_health: i32,
    /// aa2a8 - wrapping relative bearing of the last weapon impact.
    pub last_hit_bearing: u32,
    /// aa92d80 - gear actuator rail, endpoints 0..0x50000000. Values >=
    /// 0x50000000 select the deployed-gear collision allowance 0xc71c;
    /// below it the retracted allowance 0x3333. The aircraft starts with
    /// the gear down, matching the initial deployed aa348 underside offset.
    pub gear_channel: i32,
    /// Gear actuator is traversing (oracle control-byte-6 bit 0x01 latch).
    pub gear_moving: bool,
    /// Gear rail direction. True drives toward retracted; the deployed
    /// initial state therefore starts with this direction armed.
    pub gear_reversing: bool,
    /// aa86d80 - sink-rate/ground-cushion accumulator.
    pub descent: i32,
    /// aa94d80 - instantaneous lift after coupling.
    pub lift_inst: i32,
    /// aa640 - positive height above sampled terrain (no gear offset).
    pub agl: i32,
    /// aa668 - previous tick's agl (collective stabiliser damping).
    pub agl_prev: i32,
    /// two ticks old agl - the stabiliser's velocity damping term needs
    /// the one-tick clearance delta (spec §9.3 exact ordering)
    pub agl_prev2: i32,
    /// aa6b8 - altitude target for the stabilised collective.
    pub target: i32,
    /// aa690 - externally commanded altitude/clearance target written by
    /// packed control command 0xd. Object reset initialises it from the same
    /// DAT_00436224 dword as the universal object scale (0x15555).
    pub external_altitude_target: i32,
    /// aa348 - gear altitude offset, init 0xfff1a804.
    pub gear_offset: i32,
    /// aa88d80 - yaw rate W.
    pub yaw_rate: i32,
    /// 00478d80 - trainable cannon elevation servo, relative to the airframe
    /// in oracle full-circle signed-angle units. Despite the old array-family
    /// name "angular rate", COMA consumes this channel directly as the gun's
    /// articulation angle and the fire-control chase below treats it as a
    /// position servo.
    pub gun_elevation: i32,
    /// 0047cd80 - fire-control commanded cannon elevation.
    pub desired_gun_elevation: i32,
    /// 00472d80 - trainable cannon azimuth servo, relative to the airframe.
    pub gun_azimuth: i32,
    /// 0047ad80 - fire-control commanded cannon azimuth.
    pub desired_gun_azimuth: i32,
    /// Multi-cannon extension: mount one's elevation servo. Mount zero keeps
    /// the oracle-compatible flat lanes above; single-cannon aircraft leave
    /// every secondary lane at zero.
    pub secondary_gun_elevation: i32,
    /// Fire-control commanded mount-one elevation.
    pub desired_secondary_gun_elevation: i32,
    /// Multi-cannon extension: mount-one azimuth servo.
    pub secondary_gun_azimuth: i32,
    /// Fire-control commanded mount-one azimuth.
    pub desired_secondary_gun_azimuth: i32,
    /// Currently eligible mount for side-exclusive batteries. Zero is the
    /// primary/right-side default; fire control updates the lane only while
    /// a target lock resolves a side.
    pub active_cannon_mount: u8,
    /// 00476d80 - player rocket elevation launch-offset servo, chased toward
    /// the fire-control command and added to the launcher attitude once by the
    /// ROCK constructor. It is not consumed by the in-flight ROCK tick. In
    /// cg-core's object convention positive is nose-down. (The same parallel
    /// array family has different meanings on some AI object behaviors.)
    pub rocket_pitch_offset: i32,
    /// 00474d80 - fire-control commanded rocket elevation launch offset.
    pub desired_rocket_pitch_offset: i32,
    /// Enhanced-rocket (`Sim::enhanced_rockets`) horizontal launch-offset
    /// servo - the yaw counterpart to `rocket_pitch_offset`. No oracle
    /// channel exists; stock behavior keeps both lanes at zero. The value
    /// is added to launch yaw once at the same fire-gate point the pitch
    /// offset is consumed, never read by the in-flight ROCK tick.
    pub rocket_yaw_offset: i32,
    /// Commanded horizontal launch offset chased by `rocket_yaw_offset`.
    pub desired_rocket_yaw_offset: i32,
    /// Beam-riding ATGM vertical designator servo, relative to the airframe.
    /// Stock aircraft keep this invented lane zero.
    pub beam_pitch_offset: i32,
    /// Commanded vertical designator offset chased by `beam_pitch_offset`.
    pub desired_beam_pitch_offset: i32,
    /// Beam-riding ATGM horizontal designator servo, relative to the airframe.
    pub beam_yaw_offset: i32,
    /// Commanded horizontal designator offset chased by `beam_yaw_offset`.
    pub desired_beam_yaw_offset: i32,
    /// Beam-rider designator state bits (`BEAM_FLAG_*`): capability, live
    /// direct lock, and active weak target magnetism.
    pub beam_flags: u8,
    /// Ordering snapshot, not an oracle array: attitude after the §9.6
    /// attitude/forcing block. Oracle weapon dispatch runs at that point,
    /// before later force, collision, and positional integration can mutate
    /// the attitude again.
    pub fire_gate_pitch: u32,
    /// Ordering snapshot paired with `fire_gate_pitch`.
    pub fire_gate_yaw: u32,
    /// Ordering snapshot paired with `fire_gate_pitch`/`fire_gate_yaw`.
    pub fire_gate_roll: u32,
    /// aa3e8 - sideslip/weathervane angle: velocity direction minus yaw.
    pub sideslip: u32,
    /// aa3c0 - horizontal airspeed magnitude (max-component-ish per the
    /// oracle helper - Euclidean here pending byte verification of
    /// FUN_00453c63's register output).
    pub airspeed: i32,
    /// deterministic turbulence state - deterministic RNG; the oracle's
    /// FUN_00450876 stream is undecoded; any deterministic stream is
    /// behaviorally equivalent for validation purposes.
    pub rng: u32,
    /// Oracle DAT_004a2d80 - ground-contact latch. Cleared each tick in the
    /// flight path and re-set only when that tick's contact resolution
    /// engages, so the collective controller reads the *previous* tick's
    /// contact outcome rather than the current pre-integration altitude.
    pub ground_contact_prev: bool,
}

impl HelicopterDynamics {
    /// Uniform immutable view of one cannon mount's servo lanes. Index zero
    /// reads the oracle-compatible flat lanes; index one reads the
    /// multi-cannon extension lanes.
    pub fn cannon_servos(&self, mount_index: usize) -> CannonServoState {
        if mount_index == 1 {
            CannonServoState {
                elevation: self.secondary_gun_elevation,
                desired_elevation: self.desired_secondary_gun_elevation,
                azimuth: self.secondary_gun_azimuth,
                desired_azimuth: self.desired_secondary_gun_azimuth,
            }
        } else {
            CannonServoState {
                elevation: self.gun_elevation,
                desired_elevation: self.desired_gun_elevation,
                azimuth: self.gun_azimuth,
                desired_azimuth: self.desired_gun_azimuth,
            }
        }
    }

    /// Uniform mutable write of one cannon mount's servo lanes.
    pub fn set_cannon_servos(&mut self, mount_index: usize, servos: CannonServoState) {
        if mount_index == 1 {
            self.secondary_gun_elevation = servos.elevation;
            self.desired_secondary_gun_elevation = servos.desired_elevation;
            self.secondary_gun_azimuth = servos.azimuth;
            self.desired_secondary_gun_azimuth = servos.desired_azimuth;
        } else {
            self.gun_elevation = servos.elevation;
            self.desired_gun_elevation = servos.desired_elevation;
            self.gun_azimuth = servos.azimuth;
            self.desired_gun_azimuth = servos.desired_azimuth;
        }
    }

    /// Write only a mount's commanded lanes, preserving the converged
    /// positional servos.
    pub fn set_desired_cannon_servos(
        &mut self,
        mount_index: usize,
        desired_azimuth: i32,
        desired_elevation: i32,
    ) {
        if mount_index == 1 {
            self.desired_secondary_gun_azimuth = desired_azimuth;
            self.desired_secondary_gun_elevation = desired_elevation;
        } else {
            self.desired_gun_azimuth = desired_azimuth;
            self.desired_gun_elevation = desired_elevation;
        }
    }
}

impl Default for HelicopterDynamics {
    fn default() -> Self {
        HelicopterDynamics {
            rotor_rail: 0,
            rotor_moving: true,
            rotor_reversing: false,
            rotor_out: 0,
            rotor_angle: 0,
            collective_eff: 128,
            stress: 10,
            rotor_health: 10,
            engine_health: 10,
            avionics_health: 10,
            armament_health: 10,
            stability_health: 10,
            gear_health: 10,
            last_hit_bearing: 0,
            gear_channel: 5 << 28,
            gear_moving: false,
            gear_reversing: true,
            descent: 0,
            lift_inst: 0,
            agl: 0,
            agl_prev: 0,
            agl_prev2: 0,
            target: 0,
            external_altitude_target: feet(1) as i32,
            gear_offset: -940_028,
            yaw_rate: 0,
            gun_elevation: 0,
            desired_gun_elevation: 0,
            gun_azimuth: 0,
            desired_gun_azimuth: 0,
            secondary_gun_elevation: 0,
            desired_secondary_gun_elevation: 0,
            secondary_gun_azimuth: 0,
            desired_secondary_gun_azimuth: 0,
            active_cannon_mount: 0,
            rocket_pitch_offset: 0,
            desired_rocket_pitch_offset: 0,
            rocket_yaw_offset: 0,
            desired_rocket_yaw_offset: 0,
            beam_pitch_offset: 0,
            desired_beam_pitch_offset: 0,
            beam_yaw_offset: 0,
            desired_beam_yaw_offset: 0,
            beam_flags: 0,
            fire_gate_pitch: 0,
            fire_gate_yaw: 0,
            fire_gate_roll: 0,
            sideslip: 0,
            airspeed: 0,
            rng: 625_341_585,
            // Zeroed like the oracle's BSS arrays; ground-spawned airframes
            // are initialized true by their spawn paths. The latch is
            // self-correcting after one tick regardless.
            ground_contact_prev: false,
        }
    }
}

/// Oracle internal-axis to signed control-byte conversion from
/// `004ad51d..004ad56f`: arithmetic-shift `(internal + 4) >> 3`, then
/// subtract one at or above the `0x80` positive endpoint. Keyboard full
/// deflection ±0x3fc therefore reaches ±127 rather than a positive-only 128.
pub fn oracle_axis_control_byte(internal_axis: i32) -> i32 {
    let byte = (internal_axis + 4) >> 3;
    if byte >= 128 { byte - 1 } else { byte }
}

/// Raw control bytes before input-layer processing - the oracle mapper's
/// output at `DAT_004acd18` ahead of the §8 assist transforms. Bytes 0-2
/// are signed cyclic/fantail axes (±0x7f); byte 3 is the unsigned
/// collective lever 0..255 centred at 0x80.
#[derive(Debug, Clone, Copy)]
pub struct RawControlInput {
    /// Byte 0 - lateral cyclic, positive = right-side cyclic keys.
    pub roll_cyclic: i32,
    /// Byte 1 - longitudinal cyclic in oracle control units. Positive is the
    /// pull-back/aft direction and increases positive-nose-up object pitch;
    /// the semantic forward/nose-down input boundary negates before this.
    pub pitch_cyclic: i32,
    /// Byte 2 - fantail/pedal, positive = S/nose-right.
    pub pedal: i32,
    /// Byte 3 - collective lever 0..255, neutral detent 0x80.
    pub collective: i32,
    /// Right Shift scan 0x36 state - the momentary override/toggle key
    /// for the Limit Cyclic Range assist (spec §8.2).
    pub right_shift_held: bool,
    /// Byte 6 bit 0x10 altitude-lock/external-target state. This is an
    /// input-mapper level, distinct from the Vertical Stabilizer
    /// configuration bit 0x20.
    pub altitude_lock: bool,
}

/// Input-layer control processing - spec §8/§9.2 byte-exact. This layer
/// sits BETWEEN raw input and the shared caseD physics core: both flight
/// models run identical physics and differ only here, in how the control
/// bytes and control/response flags are shaped.
///
/// - bit 0x01 FANTAIL Mixed with Cyclic: control[2] = clamp(control[2] +
///   control[0], ±0x7f) - direct lateral-cyclic-to-fantail mixing.
/// - bit 0x02 Limit Cyclic Range: control[0]/control[1] scaled to 3/8
///   (arithmetic shift); Right Shift momentarily reverses the state.
/// - bit 0x08 Limit Collective overtorque cap: byte3 capped at 0xcc when
///   stress >= 0x190 and byte3 > 0xcb. In Easy mode the cap applies
///   unconditionally regardless of the configuration bit.
/// - byte6 bit 0x10 is the input-owned altitude-lock/external-target level.
/// - mode byte: Easy forces byte6 bits 0x20/0x40 on and leaves byte7 bit
///   0x08 clear (stronger damping); Advanced sets byte7 bit 0x08 and
///   takes byte6 bits 0x20/0x40 strictly from the configuration.
///
/// `stress` is the airframe's overtorque stress integrator (aa438), read
/// by the oracle mapper directly from the object arrays.
pub fn process_controls(
    raw_input: RawControlInput,
    model: crate::config::FlightModel,
    assists: &crate::config::PilotAssists,
    stress: i32,
) -> ControlFrame {
    let mut roll_cyclic = raw_input.roll_cyclic;
    let mut pitch_cyclic = raw_input.pitch_cyclic;
    let mut pedal = raw_input.pedal;
    let mut collective = raw_input.collective;

    // §8.1 FANTAIL Mixed with Cyclic - input-layer mixing, optional.
    if assists.fantail_mix_cyclic {
        pedal = (pedal + roll_cyclic).clamp(-127, 127);
    }

    // §8.2 Limit Cyclic Range - scaling active when the configuration bit
    // and the Right Shift override DISAGREE. Byte 2 is not scaled.
    let limit_active = assists.limit_cyclic_range != raw_input.right_shift_held;
    if limit_active {
        roll_cyclic = (roll_cyclic * 3) >> 3;
        pitch_cyclic = (pitch_cyclic * 3) >> 3;
    }

    // §8.3 Limit Collective to Avoid Overtorque - unconditional in Easy
    // (mode byte 0), configuration-gated in Advanced.
    let overtorque_cap = model == crate::config::FlightModel::Easy
        || assists.limit_collective_overtorque;
    if overtorque_cap && stress >= 400 && collective > 203 {
        collective = 204;
    }

    // §9.2 mode-dependent flag assembly. Byte6 bits 0x20/0x40 are forced
    // on in Easy; in Advanced they come strictly from cfg bits 0x20/0x10.
    // Byte7 bit 0x08 is set exactly when the mode byte is nonzero
    // (Advanced) - the gentler damping response.
    let easy_mode = model == crate::config::FlightModel::Easy;
    let vertical_stabilizer = assists.vertical_stabilizer || easy_mode;
    let hover_hold = assists.hover_hold || easy_mode;
    let control_flags = (if raw_input.altitude_lock { 1 << 4 } else { 0 })
        | (if vertical_stabilizer { 1 << 5 } else { 0 })
        | (if hover_hold { 1 << 6 } else { 0 });
    let response_flags = if easy_mode { 0 } else { 1 << 3 };

    ControlFrame {
        roll_cyclic,
        pitch_cyclic,
        pedal,
        collective,
        control_flags,
        response_flags,
    }
}

/// Control inputs in the oracle's byte frame.
#[derive(Debug, Clone, Copy)]
pub struct ControlFrame {
    /// Cyclic roll in oracle byte-0 units - signed, neutral 0.
    pub roll_cyclic: i32,
    /// Cyclic pitch in oracle byte-1 units - signed, neutral 0.
    pub pitch_cyclic: i32,
    /// Pedal input in oracle byte-2 units - signed, neutral 0.
    pub pedal: i32,
    /// Collective lever in oracle byte-3 units - 0..255, centred 0x80.
    pub collective: i32,
    /// Engine and pilot-assist flags from oracle byte 6.
    pub control_flags: i32,
    /// Flight-response flags from oracle byte 7; bit 8 selects gentler drag.
    pub response_flags: i32,
}

/// The centred-stick hover-damping dword dance, byte-decoded at
/// 004ac97e..004ac99c:
/// ```text
/// mov eax, packed; mov ebx, eax
/// sar al, 7        ; byte-wise: only control byte 0 (roll cyclic)
/// sar ah, 7        ; byte-wise: only control byte 1 (pitch cyclic)
/// xor eax, ebx
/// add al, ah       ; byte add, mutates the low byte the thresholds reuse
/// cmp al, 4 / ja   ; skip the extra damping shift when the sum exceeds 4
/// ```
/// Bytes 2/3 (pedal, collective) never influence the result: the xor cancels
/// them entirely. Because the byte-wise sars sign-extend only strongly
/// negative cyclic inputs, small positive cyclic still cancels to zero -
/// the damping is asymmetric by construction. Returns the post-add dword
/// (which the oracle's subsequent threshold comparisons reuse verbatim,
/// control-flow bug included) and the al sum.
fn hover_damping_dance(packed: u32) -> (u32, u8) {
    let original = packed;
    let mut result = packed;
    let low_shifted = ((result as u8) as i8 >> 7) as u8;
    result = (result & !u32::from(u8::MAX)) | u32::from(low_shifted);
    let high_shifted = (((result >> 8) as u8) as i8 >> 7) as u8;
    result = (result & !(u32::from(u8::MAX) << 8)) | (u32::from(high_shifted) << 8);
    result ^= original;
    let byte_sum = (result as u8).wrapping_add((result >> 8) as u8);
    result = (result & !u32::from(u8::MAX)) | u32::from(byte_sum);
    (result, byte_sum)
}

/// The oracle's master additive-feedback RNG (FUN_00450876, state
/// DAT_00449b08): rotate left 9, then conditionally add 0x1abb09 when the
/// rotated value's sign bit is set. One shared stream feeds wind, attitude
/// noise, turbulence and damage rolls - consumption order is observable in
/// the oracle checkpoint stream, so callers must thread a single state.
/// Delegates to the canonical step so the shared-RNG consumer ledger
/// (`cg_mission::rng_ledger`) records airframe turbulence/noise draws with
/// their call sites. `#[track_caller]` propagates the consumer location.
#[track_caller]
fn next_rng(rng_state: &mut u32) -> u32 {
    cg_mission::ai::advance_oracle_rng(rng_state)
}

/// One helicopter dynamics tick. Angles are full-circle u32; sine-table
/// lookup by angle >> 0x17 as throughout the oracle. `terrain_h` is the
/// direct world-unit cell height under the object (collision spec §3: the
/// collision terrain probe is the cell reader, not the bilinear sampler).
/// `collisions` gates collision DAMAGE only - land contact keeps its
/// positional clamp and velocity response, and water contact keeps its
/// damping/submersion response. With collisions off a hard land impact is a
/// damage-free firm landing and water submersion does not consume hull.
pub fn integrate_airframe(
    object: &mut Object,
    dynamics: &mut HelicopterDynamics,
    control: &ControlFrame,
    tick: i64,
    terrain_h: i32,
    collisions: bool,
    sin: impl Fn(u32) -> i32,
    cos: impl Fn(u32) -> i32,
) {
    // Without an external master stream this entry point threads the
    // per-object state - deterministic, but only the wind-integrated path
    // reproduces the oracle's single shared RNG consumption order. The
    // ground-contact slope probes degrade to a flat heightfield at
    // `terrain_h`: this signature receives no world sampler.
    let mut rng_state = dynamics.rng;
    let flat_terrain = |_: i32, _: i32| terrain_h;
    integrate_airframe_impl(
        object, dynamics, control, tick, terrain_h, collisions, 0, 0, &mut rng_state, sin, cos, &flat_terrain,
        CaseDTerrainContact::land(), None, &crate::vehicle::VehicleProfile::COMANCHE,
    );
    dynamics.rng = rng_state;
}

/// Airframe integration with the mission wind-vector globals DAT_00455c2c/c30.
/// `master_rng` is the oracle's single shared additive-feedback stream
/// (DAT_00449b08, held in the sim's wind state): turbulence and attitude
/// noise consume it in object-update order, interleaving with the per-tick
/// wind update exactly as the oracle does. `terrain_sample` is the bilinear
/// heightfield reader (oracle 0042caf6) consumed exclusively by the
/// ground-contact `ground_contact_align` probes - NOT the packed-cell
/// reader that produced `terrain_h`.
#[allow(clippy::too_many_arguments)]
pub fn integrate_airframe_with_wind(
    object: &mut Object,
    dynamics: &mut HelicopterDynamics,
    control: &ControlFrame,
    tick: i64,
    terrain_h: i32,
    collisions: bool,
    wind_x: i32,
    wind_z: i32,
    master_rng: &mut u32,
    sin: impl Fn(u32) -> i32,
    cos: impl Fn(u32) -> i32,
    terrain_sample: &dyn Fn(i32, i32) -> i32,
    terrain_contact: CaseDTerrainContact,
    case_d_collision: Option<CaseDObjectCollision>,
    vehicle: &crate::vehicle::VehicleProfile,
) {
    integrate_airframe_impl(
        object, dynamics, control, tick, terrain_h, collisions, wind_x, wind_z, master_rng, sin, cos,
        terrain_sample, terrain_contact, case_d_collision, vehicle,
    );
}

#[allow(clippy::too_many_arguments)]
fn integrate_airframe_impl(
    object: &mut Object,
    dynamics: &mut HelicopterDynamics,
    control: &ControlFrame,
    tick: i64,
    terrain_h: i32,
    collisions: bool,
    wind_x: i32,
    wind_z: i32,
    rng_state: &mut u32,
    sin: impl Fn(u32) -> i32,
    cos: impl Fn(u32) -> i32,
    terrain_sample: &dyn Fn(i32, i32) -> i32,
    terrain_contact: CaseDTerrainContact,
    case_d_collision: Option<CaseDObjectCollision>,
    vehicle: &crate::vehicle::VehicleProfile,
) {
    let ground_contact_yaw = object.yaw;

    // ---- §9.2 rotor output latch every 8 ticks, health-scaled
    // damage-model spec §6.1: health 6+ → 100%, 1–5 → 75%, 0 or negative
    // → 56.25% (the two 3/4 scalings compound). The multiply is computed
    // wide so the full-rail value does not wrap the 32-bit product.
    // caseD's hp<=0 head owns all of these producer lanes - the oracle's
    // dead-airframe branch writes 0x48ed80/0xaa398/0xaa370 = 0 and
    // 0xaa348 = 0xfff40003, and nothing downstream recomputes them.
    if object.hull > 0 {
        if tick & 7 == 0 {
            let mut rotor = dynamics.rotor_rail as i64;
            if dynamics.rotor_health < 6 {
                rotor = (rotor * 3) >> 2;
                if dynamics.rotor_health < 1 {
                    rotor = (rotor * 3) >> 2;
                }
            }
            dynamics.rotor_out = rotor as i32;
        }

        // ---- §8/§9.4 rotor rail: the actuator moves ±0x200000 per enabled
        // tick. Reaching either endpoint clears the persistent moving flag and
        // reverses direction for the next activation; it is not clamped as a
        // continuous input.
        if control.control_flags & 2 != 0 {
            dynamics.rotor_moving = true;
        }
        if dynamics.rotor_moving {
            let step: i32 = if dynamics.rotor_reversing {
                -vehicle.rotor_spool_step
            } else {
                vehicle.rotor_spool_step
            };
            let next_rail = dynamics.rotor_rail.wrapping_add(step);
            if (next_rail as u32) < (1 << 30) + 1 {
                dynamics.rotor_rail = next_rail;
            } else {
                dynamics.rotor_reversing = !dynamics.rotor_reversing;
                dynamics.rotor_moving = false;
            }
        }

        // ---- Landing-gear actuator rail. It uses the oracle's ±0x01000000
        // step and the rotor rail's latched-edge/endpoint-reversal shape rather
        // than continuous input: one key press starts motion, the rail traverses
        // over 80 ticks, and the next press runs the opposite direction after
        // the endpoint has been reached. The stores rail is Sim-owned weapon
        // state because weapon fire consumes it directly.
        if control.control_flags & 1 != 0 {
            dynamics.gear_moving = true;
        }
        if dynamics.gear_moving {
            let step: i32 = if dynamics.gear_reversing { -(1 << 24) } else { 1 << 24 };
            let next_rail = dynamics.gear_channel.wrapping_add(step);
            if (next_rail as u32) < (5 << 28) + 1 {
                dynamics.gear_channel = next_rail;
            } else {
                dynamics.gear_reversing = !dynamics.gear_reversing;
                dynamics.gear_moving = false;
            }
        }
        // aa348 underside offset: `-unsigned_high_product(gear_rail * 0x77ffd) - 0xbfffd`.
        // At full deployment (0x50000000) this is the byte-decoded -0xe57fc
        // contact plane used by player placement and ground contact. The
        // fuselage constant is the per-aircraft underside term: the oracle
        // hardcodes 0xbfffd (9 feet) for the Comanche; larger airframes
        // carry deeper mined values so their longer gear actually reaches
        // the ground.
        dynamics.gear_offset = unsigned_high_product(dynamics.gear_channel, 491_517)
            .wrapping_neg()
            .wrapping_sub(vehicle.gear_underside);
    }
    // DAT_004a2d80 is a latch, not a fresh altitude test: consumers here
    // observe last tick's outcome. The latch itself is the pre-integration
    // contact test delayed by one tick - verified against the oracle
    // liftoff transition, where the ground regime (attitude freeze,
    // yaw-rate forcing) persists exactly one tick past the last tick whose
    // entry altitude was at the contact plane.
    let on_ground_contact = dynamics.ground_contact_prev;
    let entry_contact = object.alt <= terrain_h as i64 - dynamics.gear_offset as i64;

    // ---- §9.3 clearance ordering: aa668/aa640 still describe the previous
    // tick while the collective controller runs. Shift aa640 into aa668 now;
    // aa640 itself is resampled only in §9.5 after attitude and before lift.
    let clearance_prev2 = dynamics.agl_prev;
    let clearance_prev1 = dynamics.agl;
    dynamics.agl_prev = clearance_prev1;

    // ---- §9.3 collective. The oracle's accepted stabiliser band is raw
    // byte 0x40..0xc0 inclusive-ish; outside it, even with the feature bit
    // set, control falls back to manual passthrough. Deflection is the
    // sign-extended low byte of raw+0x80, so neutral 0x80 is zero.
    // The whole block sits inside caseD's hp>0 arm - dead airframes keep
    // the head-written zero in aa370/aa6b8/aa438/aa488.
    if object.hull > 0 {
        let collective_byte = control.collective.clamp(0, 255) as u8;
        let external_target = control.control_flags & (1 << 4) != 0;
        let stab_band = control.control_flags & (1 << 5) != 0 && collective_byte.wrapping_sub(64) < 129;
        if external_target {
            // Control bit 0x10 bypasses the stick-band test and copies aa690
            // directly into the stabilised collective target.
            dynamics.target = dynamics.external_altitude_target;
        } else if stab_band && collective_byte.wrapping_add(144) > 31 {
            let deflection = collective_byte.wrapping_add(128) as i8 as i32;
            dynamics.target = dynamics
                .target
                .wrapping_add(deflection.wrapping_mul(vehicle.collective_target_rate))
                .clamp(0, feet(500) as i32);
        }
        if external_target || stab_band {
            // exact §9.3 controller: both terms use the previous-tick clearance
            // values because aa640 is resampled only after attitude.
            let stabilized_collective = (-(clearance_prev1 - dynamics.target) >> 12)
                + ((clearance_prev2 - clearance_prev1) >> 6)
                + 128;
            dynamics.collective_eff = stabilized_collective.clamp(0, 255);
        } else {
            dynamics.collective_eff = control.collective.clamp(0, 255);
            // Bumpless tracking reseeds the stabilised target every non-PD tick:
            // aa6b8 = aa640 airborne, and aa6b8 = 0 while the DAT_004a2d80
            // contact latch is set (004aaaef case D).
            dynamics.target = if on_ground_contact { 0 } else { clearance_prev1 };
        }
        if dynamics.stress > 449 && dynamics.collective_eff > 204 {
            dynamics.collective_eff = 204;
        }

        // ---- §9.2 torque + overtorque stress
        let torque_intermediate = signed_high_product(
            ((dynamics.collective_eff + 51) as i64 * (dynamics.rotor_out >> 16) as i64) as i32,
            26_317_056,
        );
        let torque = (torque_intermediate + 127) >> 8;
        if tick & 7 == 0 {
            let mut new_stress = dynamics.stress - 2;
            if torque < vehicle.overtorque_stress_threshold - 5 {
                new_stress = dynamics.stress - 32;
            } else if torque > vehicle.overtorque_stress_threshold {
                new_stress += torque - vehicle.overtorque_stress_threshold;
                if new_stress > vehicle.overtorque_damage_threshold {
                    dynamics.rotor_health -= 1;
                }
            }
            if new_stress >= 0 {
                dynamics.stress = new_stress;
            }
        }
    }

    // ---- §9.6 attitude. Direct-angle integration with auto-level
    // spring - NO separate pitch/roll rates in the corrected decode.
    // The whole block sits behind the oracle's contact-latch gate at
    // 004ab44a (`cmp byte [edi+0x4a2d80],al; jne 004ab6ec`), evaluated on
    // last tick's latch value BEFORE this tick's contact test: while the
    // latch is set every write in this region is skipped - airspeed aa3c0
    // and sideslip aa3e8 keep their last-computed values, yaw and
    // yaw_rate are untouched, and the speed/health noise draws do not run.
    // NOTE: roll_cyclic drives the channel the transcription calls R, pitch_cyclic
    // the one called P - but §9.1/§9.6 disagree on which array is
    // pitch vs roll. Transcribed literally; axis validation is a
    // feel-test item flagged in open issues.
    if !dynamics.ground_contact_prev {
        let mut pitch = object.pitch as i32;
        let mut roll = object.roll as i32;

        // roll channel: byte 0, negative gain, then spring
        roll = roll.wrapping_add(control.roll_cyclic.wrapping_mul(-vehicle.cyclic_gain));
        roll = roll.wrapping_add((roll >> 8).wrapping_mul(-vehicle.attitude_spring_rate));

        // pitch channel: byte 1; pitch input couples into yaw through roll
        let pitch_input = control.pitch_cyclic;
        pitch = pitch.wrapping_add(pitch_input.wrapping_mul(vehicle.cyclic_gain));
        // §4.2 ordering: the sine lookup consumes R AFTER this tick's byte-0
        // write and attitude spring - the oracle reads the updated memory
        // value, not the pre-tick attitude.
        let bank_coupling =
            ((sin(roll as u32) as i64 * (pitch_input.wrapping_mul(vehicle.bank_coupling_gain)) as i64) >> 38) as i32;
        dynamics.yaw_rate = dynamics.yaw_rate.wrapping_sub(bank_coupling);
        pitch = pitch.wrapping_add((pitch >> 8).wrapping_mul(-vehicle.attitude_spring_rate));

        // airspeed + sideslip - FUN_00453c63 byte-decoded magnitude. The
        // helper first halves both velocity components, applies the oracle's
        // carryless abs idiom, then evaluates 2*(max + 5*(min >> 4)). For pure
        // axial motion this is exactly the original unhalved component; diagonal
        // motion is deliberately max-plus-5/8-min-ish rather than Euclidean.
        let entry_velocity_x = object.vx as i32;
        let entry_velocity_z = object.vz as i32;
        let half_x = entry_velocity_x >> 1;
        let half_z = entry_velocity_z >> 1;
        let abs_x = half_x ^ (half_x >> 31);
        let abs_z = half_z ^ (half_z >> 31);
        let min_abs = abs_x.min(abs_z);
        let max_abs = abs_x.max(abs_z);
        dynamics.airspeed = max_abs
            .wrapping_add((min_abs >> 4).wrapping_mul(5))
            .wrapping_mul(2);
        // velocity direction minus yaw - full-circle angle domain; the oracle
        // stores this even at negligible speed rather than freezing sideslip
        // FUN_00453c63 returns the velocity direction in the oracle's
        // positive-longitudinal polar basis: at yaw zero, +z (aft) is angle 0,
        // +x is +90°, and physical-forward -z is the half-circle. The migration
        // must not convert this to physical-forward bearing here - the sin/cos
        // signs of the lateral-drag, lift-coupling, and weathervane byte chains
        // are all built around the positive-longitudinal result.
        // The oracle subtracts the pre-integration yaw - verified against
        // replay state, where the angular residual otherwise equals yaw_rate.
        let velocity_angle = oracle_vector_angle(entry_velocity_x, entry_velocity_z);
        dynamics.sideslip = velocity_angle.wrapping_sub(ground_contact_yaw);

        // weathervane torque - threshold on cosine-weighted airspeed
        let sideslip_angle = dynamics.sideslip;
        let cos_sideslip = cos(sideslip_angle);
        let abs_cos_sideslip = cos_sideslip ^ (cos_sideslip >> 31); // abs-without-carry idiom per spec
        let weathervane = if unsigned_high_product(abs_cos_sideslip, dynamics.airspeed) > vehicle.weathervane_threshold {
            let mut wrapped = dynamics.sideslip.wrapping_add(1 << 30);
            if wrapped > (1u32 << 31) {
                wrapped = dynamics.sideslip.wrapping_add(3u32 << 30);
            }
            signed_high_product(
                wrapped.wrapping_add(3u32 << 30) as i32,
                dynamics.airspeed.wrapping_mul(vehicle.weathervane_gain),
            )
        } else {
            0
        };

        // pedal + yaw damping
        let mut pedal = control.pedal;
        if dynamics.engine_health < 6 {
            pedal >>= 1;
            if dynamics.engine_health < 1 {
                pedal -= 20;
            }
        }
        let yaw_rate_sum = weathervane.wrapping_add(dynamics.yaw_rate);
        dynamics.yaw_rate = yaw_rate_sum - (yaw_rate_sum >> vehicle.yaw_damping_shift) + pedal.wrapping_mul(vehicle.pedal_gain);
        object.yaw = object.yaw.wrapping_sub(dynamics.yaw_rate as u32);

        // yaw increment rotates the pitch/roll pair - temporaries captured
        // BEFORE either assignment per the spec's explicit warning
        let yaw_step_angle = ((-dynamics.yaw_rate).wrapping_add(1 << 22) as u32) as u32;
        let pitch_snapshot = pitch;
        let roll_snapshot = roll;
        pitch = (signed_high_product(pitch_snapshot, cos(yaw_step_angle)) - signed_high_product(roll_snapshot, sin(yaw_step_angle))) * 2;
        pitch = pitch.clamp(-2_013_265_920, 2_013_265_920);
        roll = (signed_high_product(roll_snapshot, cos(yaw_step_angle)) + signed_high_product(pitch_snapshot, sin(yaw_step_angle))) * 2;
        roll = roll.clamp(-1_879_048_192, 1_879_048_192);

        object.pitch = pitch as u32;
        object.roll = roll as u32;

        // ---- §9.6 speed/health attitude forcing (oracle dump lines 462-497).
        // At high airspeed the rotor disk flaps back: a per-tick nose-down bias
        // the spring equilibrates around ~25 degrees, strengthening above
        // 0x39900, plus turbulence noise. At low speed the noise appears only
        // with a damaged system channel. Channel mapping follows the rotation
        // mixing above: Rust pitch is oracle 80d80, Rust roll is oracle 82d80.
        if (dynamics.airspeed as u32) < vehicle.flapback_onset as u32 {
            // damage-model spec §6.3: the stability/flight-control channel
            // aa500 drives the low-speed damage noise. The byte branch splits at
            // health 4/8: values 5..8 use the weaker >>9 perturbation, values <=4
            // fall through to the shared high-speed-strength >>8 noise path.
            if dynamics.stability_health < 9 {
                let noise_shift = if dynamics.stability_health <= 4 { 8 } else { 9 };
                let roll_noise = next_rng(rng_state) as i32;
                let pitch_noise = next_rng(rng_state) as i32;
                object.roll = (roll.wrapping_add(roll_noise >> noise_shift)) as u32;
                object.pitch = (pitch.wrapping_add(pitch_noise >> noise_shift)) as u32;
            }
        } else {
            let bias = if (dynamics.airspeed as u32) > vehicle.flapback_strong_onset as u32 {
                vehicle.flapback_bias_strong
            } else {
                vehicle.flapback_bias
            };
            // Oracle bytes subtract this positive bias in the positive-nose-up
            // attitude frame, producing nose-down flap-back.
            pitch = pitch.wrapping_sub(bias);
            roll = roll.wrapping_add(bias >> 1);
            let roll_noise = next_rng(rng_state) as i32;
            let pitch_noise = next_rng(rng_state) as i32;
            roll = roll.wrapping_add(roll_noise >> 8);
            pitch = pitch.wrapping_add(pitch_noise >> 8);
            // The byte stream stores the forced values directly. The normal
            // post-yaw clamps above are not repeated after this block.
            object.pitch = pitch as u32;
            object.roll = roll as u32;
            if dynamics.stability_health < 1 {
                // damage-model spec §6.3: catastrophic departure - at high
                // airspeed with a failed stability channel the hull itself
                // ticks down and the object enters death processing.
                object.hull -= 1;
            }
        }
    }

    // Oracle weapon dispatch occurs after the attitude/forcing block and
    // before the force/collision integration below. Snapshot the exact
    // attitude visible to that dispatch point so ordnance construction can
    // preserve oracle ordering without splitting this integrator in half.
    dynamics.fire_gate_pitch = object.pitch;
    dynamics.fire_gate_yaw = object.yaw;
    dynamics.fire_gate_roll = object.roll;

    // ---- §9.5 terrain clearance. The direct reader runs here, after
    // attitude and before §9.7 lift/contact. It stores ordinary positive
    // height above terrain with no gear offset; aa668 was already updated by
    // the collective controller at the top of this tick.
    let altitude = object.alt as i32;
    let terrain_minus_altitude = terrain_h.wrapping_sub(altitude);
    dynamics.agl = terrain_minus_altitude.wrapping_neg();
    // aa640 remains uncapped wrapping state; only the local lift attenuation
    // value receives the oracle's unsigned comparison/cap.
    let mut lift_agl = dynamics.agl as u32;
    if lift_agl > feet(50) as u32 - 1 && terrain_minus_altitude != -(feet(50) as i32) {
        lift_agl = feet(50) as u32;
    }

    // ---- §9.7 descent accumulator + lift computation
    // The caseD prologue applies a separate high-altitude vertical damping
    // term before the descent accumulator reads velocity. At and above
    // 0x5e00000 object units, upward velocity is reduced by the altitude
    // excess shifted down by fourteen; downward velocity is untouched.
    let mut vertical_velocity = object.vy as i32;
    if altitude >= vehicle.ceiling_altitude && vertical_velocity >= 0 {
        vertical_velocity = vertical_velocity.wrapping_sub(altitude.wrapping_sub(vehicle.ceiling_altitude) >> vehicle.ceiling_damping_shift);
        object.vy = i64::from(vertical_velocity);
    }
    let mut descent = if vertical_velocity < 0 {
        dynamics.descent + ((-vertical_velocity) >> 7) - 490
    } else {
        dynamics.descent - 490
    };
    if descent < 0 {
        descent = 0;
    }
    descent -= descent >> 8;
    dynamics.descent = descent;

    let mut translational = dynamics.airspeed >> 6;
    if translational > 1_800 {
        translational = 1_800;
    }
    if translational < 0 {
        translational = 0;
    }
    let translational = crate::vehicle::scale_fixed(translational, vehicle.translational_lift_scale);

    let lift_factor = (dynamics.rotor_out >> 17) + dynamics.descent + translational;

    // ---- §9.7 rotor-angle accumulator. Unlike the NPC HELO expression,
    // caseD reuses the completed player lift factor: effective rotor output
    // plus descent and translational-lift terms, biased by gravity sar 3.
    // Positive excess accumulates `* 0x2000` into aa84d80. The plot consumes
    // this angle but never feeds it back into the force calculation.
    let rotor_excess = lift_factor.wrapping_add(vehicle.gravity_bias >> 3);
    if rotor_excess >= 0 {
        dynamics.rotor_angle = dynamics
            .rotor_angle
            .wrapping_add((rotor_excess as u32).wrapping_mul(1 << 13));
    }

    let torque_factor = (dynamics.collective_eff * 3 + 160) >> 1;
    let ground_factor = vehicle.ground_effect_base.wrapping_sub((lift_agl as i32) >> 1);
    let torque_product = (ground_factor as u32).wrapping_mul(torque_factor as u32);
    dynamics.lift_inst = (((torque_product as u64) * (lift_factor as u32 as u64)) >> 32) as u32 as i32;
    dynamics.lift_inst = crate::vehicle::scale_fixed(dynamics.lift_inst, vehicle.lift_scale);

    // Preserve the raw §9.7 lift for the ground-impact expression; the
    // attitude/forward-speed coupling below overwrites lift_inst.
    let raw_lift = dynamics.lift_inst;

    let contact_plane = terrain_h as i64 - dynamics.gear_offset as i64;
    let water_contact = terrain_contact.water && object.alt <= contact_plane;
    if object.alt <= contact_plane && !terrain_contact.water {
        // Player contact path 004ac1b3: `call 004a82f1` writes the
        // slope-derived pitch/roll - probed through the bilinear sampler
        // 0042caf6, never the packed-cell reader that produced
        // `terrain_h` - plus its mean-probe altitude, which the caller
        // then overwrites with the gear-offset floor (`alt = ebp`).
        crate::flight::ground_contact_align(object, |x_coord, z_coord| terrain_sample(x_coord, z_coord));
        object.alt = contact_plane;
        if object.hull > 0 {
            // Live hull (DAT_0046cd80 > 0): the slope-derived pitch takes
            // the -0x2d82d80 nose-down trim (`mov ebp,eax` reloads ebp
            // from the align result first), then the sign-xor pseudoabs
            // attitude sum is slope-gated.
            object.pitch = object
                .pitch
                .wrapping_add(cg_mission::WING_SECONDARY_PITCH_TRIM as u32);
            let attitude_sum = crate::sim::pseudoabs32(object.pitch as i32)
                .wrapping_add(crate::sim::pseudoabs32(object.roll as i32));
            if attitude_sum > crate::sim::GROUND_PITCH_SLOPE_THRESHOLD as u32 {
                // The oracle diverts to the ground-scrape path 004ac29d
                // here - not yet ported; the touchdown tail below still
                // runs for now.
            }
        } else {
            // Dead-hull shipped quirk: ebp is never reloaded from the
            // slope result on this path, so pitch receives
            // floor - 0x2d82d80 directly instead of slope + trim.
            object.pitch = (contact_plane as i32)
                .wrapping_add(cg_mission::WING_SECONDARY_PITCH_TRIM) as u32;
        }
        // Yaw is deliberately NOT restored: the oracle never writes yaw
        // on the contact path, so on a touchdown tick whose latch was
        // clear at entry the attitude block's yaw integration stands
        // (004ab5xx `Y += -yaw_rate` already ran). Restoring entry yaw
        // here eats exactly one decayed-yaw_rate step - observed as a
        // permanent 0x99100 yaw skew at the first liftoff.
        dynamics.yaw_rate = 647_168;

        let mut velocity_x = (object.vx as i32) >> 1;
        let mut velocity_z = (object.vz as i32) >> 1;
        let impact = (object.vy as i32).wrapping_add(vehicle.gravity_bias).wrapping_add(raw_lift);
        let mut velocity_y = if impact < 0 {
            let allowance = if dynamics.gear_channel >= 5 << 28 {
                vehicle.landing_allowance_gear_down
            } else {
                vehicle.landing_allowance_gear_up
            };
            let impact_excess = impact.wrapping_add(allowance);
            if impact_excess < 0 {
                let hull_delta = (impact_excess >> 8).wrapping_sub(1);
                if collisions {
                    object.hull += hull_delta as i64;
                    dynamics.gear_health += hull_delta >> 1;
                }
            }
            0
        } else {
            impact
        };

        let vertical_shift = if control.response_flags & 8 != 0 { 10 } else { 9 };
        object.alt = crate::object::object_position_add(object.alt, velocity_y as i64);
        velocity_y = velocity_y.wrapping_sub(velocity_y.wrapping_mul(3) >> vertical_shift);

        let mut horizontal_damping_shift = vertical_shift - 1;
        let mut damping_band_value = dynamics.airspeed as u32;
        if (dynamics.airspeed as u32) < 12_280 && control.control_flags & (1 << 6) != 0 {
            let packed = (control.roll_cyclic as u8 as u32)
                | ((control.pitch_cyclic as u8 as u32) << 8)
                | ((control.pedal as u8 as u32) << 16)
                | ((control.collective as u8 as u32) << 24);
            let (transformed_packed, byte_sum) = hover_damping_dance(packed);
            if byte_sum <= 4 {
                horizontal_damping_shift >>= 1;
            }
            damping_band_value = transformed_packed;
        }
        if damping_band_value > vehicle.damping_band_low as u32 {
            horizontal_damping_shift += 1;
        }
        if damping_band_value > vehicle.damping_band_high as u32 {
            horizontal_damping_shift -= 1;
        }
        object.x = crate::object::object_position_add(object.x, velocity_x as i64);
        object.z = crate::object::object_position_add(object.z, velocity_z as i64);
        velocity_x -= velocity_x >> (horizontal_damping_shift & 31);
        velocity_z -= velocity_z >> (horizontal_damping_shift & 31);
        object.vx = velocity_x as i64;
        object.vz = velocity_z as i64;
        object.vy = velocity_y as i64;
        dynamics.ground_contact_prev = entry_contact;
        // The oracle flag byte (DAT_004452e0) is template classification,
        // not per-tick airborne state: a parked-then-flying player holds
        // bit 0x10 across an entire capture (c1m4 ticks 0-6000 show 0xb3
        // unchanged), so the contact path never rewrites it.
        return;
    }

    // Water centre contact (004ac0c0..004ac1f8): terrain character bytes
    // >= 0xf0 bypass `ground_contact_align` and the gear-offset positional
    // clamp entirely. The airframe continues through the ordinary force
    // construction below after strong low-speed damping, so it submerges
    // instead of landing on the surface.
    let mut water_contact_latch = false;
    if water_contact {
        // Oracle compare at 004ac107: the object centre dies at or below
        // `terrain_height - type+0x9c`. Build that threshold with wrapping
        // dword arithmetic before the signed comparison.
        let upper_extent = cg_mission::signed_dword(terrain_contact.upper_extent);
        let submersion_threshold = cg_mission::signed_dword_add(i64::from(terrain_h), -upper_extent);
        if cg_mission::signed_dword(object.alt) <= submersion_threshold && collisions {
            // Full-submersion terminal branch: hull is zeroed and caseD
            // returns before force construction or integration.
            object.hull = 0;
            dynamics.ground_contact_prev = true;
            return;
        }

        // Partial submersion hull loss is cadenced by the master tick low
        // nibble. `collisions` is a host testing switch outside the oracle
        // model and suppresses this damage lane only; the positional water
        // response still runs.
        if collisions && tick & 0xf == 0 {
            object.hull -= 1;
            if object.hull <= 0 {
                water_contact_latch = true;
            }
        }

        // aa9ad80 vertical damping: the shift selector is the oracle's
        // sign test on `vy >> 4`, not merely a sign test on `vy`. Negative
        // (descending) velocity loses a sixteenth; non-negative velocity
        // loses a sixty-fourth.
        let velocity_y = object.vy as i32;
        let vertical_decay = if (velocity_y >> 4) >= 0 {
            velocity_y >> 6
        } else {
            velocity_y >> 4
        };
        object.vy = i64::from(velocity_y.wrapping_sub(vertical_decay));
        // The force/integration tail below reads the velocity lane after
        // this in-place water write; keep the local pre-contact copy in
        // sync rather than accidentally resurrecting the undamped value.
        vertical_velocity = object.vy as i32;
        // Horizontal water drag is a sixteenth per axis per tick.
        object.vx = i64::from((object.vx as i32).wrapping_sub((object.vx as i32) >> 4));
        object.vz = i64::from((object.vz as i32).wrapping_sub((object.vz as i32) >> 4));
        // The same water arm damps the attitude lanes in place: oracle
        // 80d80 toward zero and 82d80 toward +0x2d82d8, both by 1/128 of
        // the signed angular error. There is no attitude snap or yaw write.
        let pitch = object.pitch as i32;
        object.pitch = pitch.wrapping_sub(pitch >> 7) as u32;
        let roll = object.roll as i32;
        object.roll = roll
            .wrapping_sub(roll.wrapping_sub(0x2d82d8) >> 7)
            as u32;
    }

    // The contact-latch gate above already skipped the attitude writes a
    // freeze overlay would undo: on an airborne tick whose latch was set at
    // entry the oracle leaves pitch/roll/yaw/yaw_rate untouched entirely
    // (004ab44a gate) - no writes, no yaw_rate forcing - while the §9.8/§9.9
    // force and integration path below still runs.

    // ---- §9.8 force construction. NO direct cyclic thrust - cyclic
    // affects attitude, attitude tilts the lift vector. Sideslip drag:
    let mut lateral_force = crate::vehicle::scale_fixed(
        sideslip_drag_force(sin(dynamics.sideslip), dynamics.airspeed, control.response_flags),
        vehicle.sideslip_drag_scale,
    );
    let mut forward_force = 0i32;

    let pitch_angle = object.pitch;
    let roll_angle = object.roll;
    // Byte-exact ordering at 004ac829-004ac85c: load cosine, wrapping-negate
    // it, arithmetic-shift by four, signed high-multiply by sine of pitch,
    // signed high-multiply by airspeed, then add raw lift with dword wrap.
    // The wrapping negation is semantically important at the oracle's
    // negative table peak.
    let coupling = signed_high_product(signed_high_product(cos(dynamics.sideslip as u32).wrapping_neg() >> 4, sin(pitch_angle)), dynamics.airspeed);
    let mut total_lift = coupling.wrapping_add(dynamics.lift_inst);
    if total_lift < 0 {
        total_lift = 0;
    }
    dynamics.lift_inst = total_lift;
    let half_lift = total_lift >> 1;

    // vertical component - the exact wrapping unsigned sequence per spec
    let cosine_product = unsigned_high_product(cos(roll_angle), cos(pitch_angle)).wrapping_mul(4);
    let vertical_force = (((cosine_product as u32 as u64) * (half_lift as u32 as u64)) >> 32) as u32 as i32;

    forward_force = forward_force.wrapping_add(sine_table_product(sine_table_product(half_lift, cos(roll_angle)), sin(pitch_angle)));
    lateral_force = lateral_force.wrapping_sub(sine_table_product(sine_table_product(half_lift, cos(pitch_angle)), sin(roll_angle)));

    // ---- §4.2 object-collision response (004ac67a..004ac761). The
    // caller's FUN_0044fccd sweep ran on this tick's entry lanes; the
    // momentum pushback and the cadenced kick land on the velocity lanes
    // here - after the scan region, before the §9.9 force adds and
    // position integration - so the impulse is visible in the same
    // tick's integrated position.
    if !entry_contact {
        if let Some(collision) = case_d_collision {
            if collision.damaging {
                // FUN_0040db62 with ax=0x2703 - the contact-report sound
                // draw, byte-ordered ahead of the kick writes at 004ac6cf.
                let _ = next_rng(rng_state);
                object.hull -= collision.subject_pulse;
                object.damage += collision.subject_pulse;
                dynamics.stability_health -= collision.scan_vclass;
                dynamics.yaw_rate = 1 << 24;
            }
            object.vx += i64::from(collision.push_x);
            object.vz += i64::from(collision.push_z);
        }
    }

    // ---- §9.9 force application + integration
    let yaw_angle = object.yaw;
    let mut velocity_x = object.vx as i32;
    let mut velocity_z = object.vz as i32;
    velocity_x = velocity_x.wrapping_add(sine_table_product(forward_force, sin(yaw_angle)));
    velocity_z = velocity_z.wrapping_add(sine_table_product(forward_force, cos(yaw_angle)));
    let wind_force_x = crate::vehicle::scale_fixed(wind_x, vehicle.wind_scale);
    let wind_force_z = crate::vehicle::scale_fixed(wind_z, vehicle.wind_scale);
    velocity_x = velocity_x.wrapping_add(sine_table_product(lateral_force, cos(yaw_angle))).wrapping_add(wind_force_x);
    velocity_z = velocity_z.wrapping_sub(sine_table_product(lateral_force, sin(yaw_angle)).wrapping_add(wind_force_z));

    // vertical: turbulence + gravity bias halved + vertical force
    let turbulence_draw = next_rng(rng_state) as i32;
    let turbulence_term = crate::vehicle::scale_fixed(turbulence_draw >> 23, vehicle.turbulence_scale);
    let mut velocity_y = vertical_velocity
        .wrapping_add((turbulence_term.wrapping_add(vehicle.gravity_bias)) >> 1)
        .wrapping_add(vertical_force);

    // integration + damping, exact order
    let vertical_shift = if control.response_flags & 8 != 0 { 10 } else { 9 };
    object.alt = crate::object::object_position_add(object.alt, velocity_y as i64);
    velocity_y = velocity_y.wrapping_sub(velocity_y.wrapping_mul(3) >> vertical_shift);

    let mut horizontal_damping_shift = vertical_shift - 1;
    // HoverHold/centred-stick branch, byte-decoded at 004ac972..004ac9b8.
    // The oracle reuses EAX: once the packed-control branch is entered, the
    // two later threshold tests observe the transformed packed dword rather
    // than airspeed. Preserve that original control-flow bug exactly.
    let mut damping_band_value = dynamics.airspeed as u32;
    if (dynamics.airspeed as u32) < 12_280 && control.control_flags & (1 << 6) != 0 {
        let packed = (control.roll_cyclic as u8 as u32)
            | ((control.pitch_cyclic as u8 as u32) << 8)
            | ((control.pedal as u8 as u32) << 16)
            | ((control.collective as u8 as u32) << 24);
        let (transformed_packed, byte_sum) = hover_damping_dance(packed);
        if byte_sum <= 4 {
            horizontal_damping_shift >>= 1;
        }
        damping_band_value = transformed_packed;
    }
    // Airspeed-dependent horizontal damping bands (oracle lines 1284-1289):
    // above 0x1b950 the shift widens - halves the damping so cruise flight
    // keeps its energy - and above 0x3510c it narrows back.
    if damping_band_value > vehicle.damping_band_low as u32 {
        horizontal_damping_shift += 1;
    }
    if damping_band_value > vehicle.damping_band_high as u32 {
        horizontal_damping_shift -= 1;
    }
    object.x = crate::object::object_position_add(object.x, velocity_x as i64);
    object.z = crate::object::object_position_add(object.z, velocity_z as i64);
    velocity_x -= velocity_x >> (horizontal_damping_shift & 31);
    velocity_z -= velocity_z >> (horizontal_damping_shift & 31);

    object.vx = velocity_x as i64;
    object.vz = velocity_z as i64;
    object.vy = velocity_y as i64;

    // The oracle has no post-integration ground re-check: its only contact
    // test (004ac06c) runs on the pre-integration altitude. A descent that
    // ends the tick below the contact plane is caught by next tick's
    // pre-integration test and handled by the §9.10 contact path then -
    // the snap, velocity halving and impact damage all land one tick later
    // than an eager post-integration clamp would produce.
    // DAT_004a2d80 for the next tick is this tick's pre-integration contact
    // test - a pure one-tick delay, verified against the oracle liftoff
    // transition. Water is deliberately not ground contact: the latch is
    // set only by the oracle's fatal water branches, while nonfatal partial
    // submersion leaves the airframe in the airborne regime.
    dynamics.ground_contact_prev = if water_contact {
        water_contact_latch
    } else {
        entry_contact
    };
    // Flag bit 0x10 is template classification (air-class), not airborne
    // state - the oracle lane never observes a per-tick rewrite.
}

/// The oracle vector-angle quantization at DAT_00453d1c is indexed by
/// `(minor << 10) / major`; values are `atan(i/1024)` in full-circle units.
/// `atan_table` reproduces that quantized curve mathematically rather than
/// embedding the retail executable's table.
fn atan_table_entry(index: usize) -> u32 {
    crate::atan_table::atan_table_entry(index)
}

/// Byte-decoded oracle vector angle FUN_00453c63. Both inputs are halved
/// first, magnitudes use the carryless XOR-abs idiom (off by one for
/// negative inputs - deliberately reproduced), then a 3-bit quadrant/swap
/// code selects the base angle from the 8-entry table at DAT_00453cfc and
/// the arctan fragment is XOR-merged in. Returns the full-circle angle in
/// the oracle's positive-longitudinal basis. Verified bit-exact against
/// oracle replay state for pre-integration (vx in ECX, vz in EAX) inputs.
/// ECX also receives a magnitude approximation in the oracle; that part is
/// reproduced inline at the call sites (airspeed).
pub fn oracle_vector_angle(x_component: i32, z_component: i32) -> u32 {
    const QUADRANT: [u32; 8] = [
        (1 << 30) - 1, 0, 3 * (1 << 30), u32::MAX, 1 << 30, (1 << 31) - 1, 3 * (1 << 30) - 1, 1 << 31,
    ];
    let x_half = x_component >> 1;
    let z_half = z_component >> 1;
    let mut octant: u32 = if z_half < 0 { 1 } else { 0 };
    let z_magnitude = (z_half ^ (z_half >> 31)) as u32;
    octant = octant.wrapping_mul(2);
    if x_half < 0 {
        octant = octant.wrapping_add(1);
    }
    octant = octant.wrapping_mul(2);
    let x_magnitude = (x_half ^ (x_half >> 31)) as u32;
    let (minor, major) = if x_magnitude > z_magnitude {
        (z_magnitude, x_magnitude)
    } else {
        octant = octant.wrapping_add(1);
        (x_magnitude, z_magnitude)
    };
    let mut angle = QUADRANT[(octant & 7) as usize];
    if major != 0 {
        let atan_index = (((minor as u64) << 10) / (major as u64)) as usize;
        angle ^= atan_table_entry(atan_index);
    }
    angle
}

/// Full-circle polar angle of a horizontal offset (offset_x, offset_z) in the oracle
/// rotator's positive-longitudinal convention - the angle whose sin/cos
/// proportions match `(offset_x, offset_z)`. Positive longitudinal is aft, not physical
/// forward. Object-collision pushback uses this convention because its
/// impulse is applied through the same positive sine/cosine basis.
/// Deterministic integer math; accurate to the
/// binary-search resolution.
pub fn bearing_angle(offset_x: i32, offset_z: i32) -> u32 {
    if offset_x == 0 && offset_z == 0 {
        return 0;
    }
    let abs_x = offset_x.unsigned_abs() as u64;
    let abs_z = offset_z.unsigned_abs() as u64;
    let minor = abs_x.min(abs_z);
    let major = abs_x.max(abs_z);
    // ratio = tan(phi) in 2^31 fixed point, phi in [0, 45°] measured from
    // the dominant axis.
    let ratio = (minor << 31) / major.max(1);
    let mut low = 0u32;
    let mut high = 1u32 << 29; // 45°
    for _ in 0..24 {
        let mid = low + (high - low) / 2;
        let sin_half = cg_mission::fixed_trig::sin32(mid);
        let cos_half = cg_mission::fixed_trig::cos32(mid);
        // compare sin/cos against ratio/2^31 without division:
        // sin*2^31 ? ratio*cos
        let sin_scaled = sin_half << 31;
        let cos_scaled = ratio as i64 * cos_half;
        if sin_scaled < cos_scaled {
            low = mid;
        } else {
            high = mid;
        }
    }
    let phi = low; // angle from the dominant axis, in [0, 45°]
    // base angle measured from +z toward +x in the first quadrant
    let base = if abs_z >= abs_x { phi } else { (1u32 << 30).wrapping_sub(phi) };
    match (offset_x >= 0, offset_z >= 0) {
        (true, true) => base,
        (true, false) => (1u32 << 31).wrapping_sub(base),
        (false, false) => (1u32 << 31).wrapping_add(base),
        (false, true) => 0u32.wrapping_sub(base),
    }
}

/// Physical-forward bearing of a horizontal world offset: the object yaw
/// whose nose vector `(-sin yaw, -cos yaw)` points along `(offset_x, offset_z)`. Use this
/// for semantic nose-relative directions such as victim hit sectors - but NOT
/// for aa3e8 velocity/sideslip, whose byte-decoded producer uses the opposite
/// positive-longitudinal basis.
pub fn forward_bearing_angle(offset_x: i32, offset_z: i32) -> u32 {
    bearing_angle(offset_x.wrapping_neg(), offset_z.wrapping_neg())
}

/// Damage-model spec §4.2 - directional subsystem damage for a surviving
/// aircraft victim (oracle `004aaa49`). `attacker_bearing` is the wrapping
/// horizontal bearing FROM the victim TO the damaging object. Behaviour:
///
/// - a 1/8 random outcome subtracts `(payload + 4) >> 2` from the
///   stability/flight-control cell aa500 instead of using a directional slot;
/// - the relative hit bearing (attacker bearing minus victim yaw) selects
///   the damaged sector - front hits reduce aa4b0 (avionics), either side
///   sector reduces aa488 (main rotor), rear hits reduce aa460 (engine);
/// - the damage payload scales as `(payload + 3) >> 1` - ceil(payload/2)
///   for positive integer payloads;
/// - subtraction is unclamped: subsystem health can go negative.
pub fn apply_directional_hit(
    dynamics: &mut HelicopterDynamics,
    victim_yaw: u32,
    attacker_bearing: u32,
    payload: i32,
    random_bits: u32,
) {
    if random_bits & 7 == 0 {
        dynamics.stability_health -= (payload + 4) >> 2;
        return;
    }
    let relative_bearing = attacker_bearing.wrapping_sub(victim_yaw);
    dynamics.last_hit_bearing = relative_bearing;
    let scaled_payload = (payload + 3) >> 1;
    if relative_bearing < degrees(35) {
        dynamics.avionics_health -= scaled_payload; // front sector, < ~35°
    } else if relative_bearing < degrees(135) {
        dynamics.rotor_health -= scaled_payload; // side sector, ~35°–135°
    } else if relative_bearing < degrees(225) {
        dynamics.engine_health -= scaled_payload; // rear sector, ~135°–225°
    } else if relative_bearing < degrees(325) {
        dynamics.rotor_health -= scaled_payload; // side sector, ~225°–325°
    } else {
        dynamics.avionics_health -= scaled_payload; // front sector, >= ~325°
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flight::SinTable;
    use crate::object::{Behavior, Object};

    fn heli() -> Object {
        Object {
            generation: 0, alive: true, behavior: Behavior::Helicopter, unit: None,
            x: 0, z: 0, alt: 0, flags: 0x20, damage: 0, hull: 500, age: 0, vx: 0, vz: 0, vy: 0,
            pitch: 0, yaw: 0, roll: 0, rotor: 0, blast_radius: 0, dynamics: HelicopterDynamics::default(),
        }
    }

    fn control_frame(collective: i32) -> ControlFrame {
        ControlFrame { roll_cyclic: 0, pitch_cyclic: 0, pedal: 0, collective, control_flags: 0, response_flags: 0 }
    }

    fn integrate_water_tick(object: &mut Object, dynamics: &mut HelicopterDynamics, tick: i64, upper_extent: i64) {
        let table = SinTable::new();
        let sampler = |_: i32, _: i32| 0;
        let mut rng_state = dynamics.rng;
        integrate_airframe_with_wind(
            object,
            dynamics,
            &control_frame(0x80),
            tick,
            0,
            true,
            0,
            0,
            &mut rng_state,
            |angle| table.sin(angle),
            |angle| table.cos(angle),
            &sampler,
            CaseDTerrainContact::water(upper_extent),
            None,
            &crate::vehicle::VehicleProfile::COMANCHE,
        );
    }

    #[test]
    fn internal_axis_byte_conversion_matches_oracle_rounding_and_endpoint() {
        assert_eq!(oracle_axis_control_byte(0x3fc), 0x7f);
        assert_eq!(oracle_axis_control_byte(-0x3fc), -0x7f);
        assert_eq!(oracle_axis_control_byte(0x200), 0x40);
        assert_eq!(oracle_axis_control_byte(-0x200), -0x40);
        // These small magnitudes distinguish the oracle's arithmetic-shift
        // conversion from truncating `/8` division.
        assert_eq!(oracle_axis_control_byte(4), 1);
        assert_eq!(oracle_axis_control_byte(-5), -1);
    }

    #[test]
    fn high_speed_flapback_is_negative_nose_down_in_object_frame() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 20;
        object.vz = 0x39902; // strong-flapback branch after the oracle helper's halving/rounding
        let mut dynamics = HelicopterDynamics::default();
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert_eq!(dynamics.airspeed, 0x39902);
        eprintln!(
            "high-speed flapback first tick: airspeed={:#x} pitch={:#x} ({:.3}deg nose-down)",
            dynamics.airspeed,
            object.pitch,
            (object.pitch as i32) as f64 * 360.0 / 4294967296.0
        );
        assert!(
            (object.pitch as i32) < -(0x16c16c0 - 0x0080_0000),
            "oracle flap-back subtraction produces negative nose-down pitch in positive-up angles: pitch={:#x}",
            object.pitch
        );
    }

    #[test]
    fn rotor_angle_uses_cased_lift_excess_accumulator() {
        let table = SinTable::new();
        let mut object = heli();
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_moving = false;
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        // lift_factor 0x2000 plus gravity bias -0x610 sar 3 (-0xc2),
        // accumulated as excess * 0x2000 on the first tick.
        assert_eq!(dynamics.rotor_angle, ((0x2000 - 0xc2) * 0x2000) as u32);
    }

    #[test]
    fn external_altitude_bit_consumes_commanded_target_in_stabilized_controller() {
        let table = SinTable::new();
        let mut object = heli();
        let mut dynamics = HelicopterDynamics::default();
        dynamics.external_altitude_target = 0x100000;
        let mut frame = control_frame(0x80);
        frame.control_flags = 0x10;
        integrate_airframe(&mut object, &mut dynamics, &frame, 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert_eq!(dynamics.target, 0x100000);
        assert_eq!(dynamics.collective_eff, 0xff, "positive target error saturates upward collective");

        let mut object = heli();
        let mut dynamics = HelicopterDynamics::default();
        dynamics.external_altitude_target = 0x100000;
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert_eq!(dynamics.target, 0, "without byte6 bit 0x10 the external target is inert");
        assert_eq!(dynamics.collective_eff, 0x80);
    }

    #[test]
    fn vehicle_profile_cyclic_gain_changes_attitude_response() {
        let table = SinTable::new();
        let run_once = |vehicle: &crate::vehicle::VehicleProfile| -> u32 {
            let mut object = heli();
            object.alt = 0x2000000;
            let mut dynamics = HelicopterDynamics::default();
            dynamics.rotor_rail = 0x4000_0000;
            dynamics.rotor_moving = false;
            let mut frame = control_frame(0x80);
            frame.pitch_cyclic = 100;
            let mut rng_state = dynamics.rng;
            let sampler = |_: i32, _: i32| 0;
            integrate_airframe_with_wind(
                &mut object,
                &mut dynamics,
                &frame,
                1,
                0,
                true,
                0,
                0,
                &mut rng_state,
                |angle| table.sin(angle),
                |angle| table.cos(angle),
                &sampler,
                CaseDTerrainContact::land(),
                None,
                vehicle,
            );
            object.pitch
        };
        let stock = run_once(&crate::vehicle::VehicleProfile::COMANCHE);
        let mut agile = crate::vehicle::VehicleProfile::COMANCHE;
        agile.cyclic_gain *= 2;
        let modified = run_once(&agile);
        assert_ne!(stock, 0, "cyclic input must produce an attitude response");
        assert_ne!(
            stock, modified,
            "a non-stock vehicle profile must change integrator behavior - the seam is live"
        );
    }

    fn run(object: &mut Object, dynamics: &mut HelicopterDynamics, frame: &ControlFrame, ticks: i64, table: &SinTable) {
        for tick in 0..ticks {
            let mut dynamics_state = *dynamics;
            integrate_airframe(object, &mut dynamics_state, frame, tick, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            *dynamics = dynamics_state;
            if !object.alive {
                break;
            }
        }
    }

    #[test]
    fn idle_collective_does_not_launch() {
        let table = SinTable::new();
        let mut object = heli();
        let mut dynamics = HelicopterDynamics::default();
        run(&mut object, &mut dynamics, &control_frame(0x40), 1200, &table);
        assert!(
            object.alt < 0x80000 * 5,
            "idle must not launch: alt={:#x} vy={} rotor={:#x}",
            object.alt, object.vy, dynamics.rotor_out
        );
    }

    #[test]
    fn full_collective_eventually_lifts_off() {
        let table = SinTable::new();
        let mut object = heli();
        let mut dynamics = HelicopterDynamics::default();
        run(&mut object, &mut dynamics, &control_frame(0), 600, &table);
        assert!(dynamics.rotor_out > 0x3000_0000, "rotor spooled: {:#x}", dynamics.rotor_out);
        run(&mut object, &mut dynamics, &control_frame(0xff), 600, &table);
        assert!(
            object.alt > 0,
            "full collective must lift off: alt={:#x} lift={:#x}",
            object.alt, dynamics.lift_inst
        );
    }

    #[test]
    fn contact_latch_skips_whole_attitude_block_for_one_tick() {
        // Oracle 004ab44a: `cmp byte [edi+0x4a2d80],al; jne 004ab6ec` - the
        // gate is evaluated on last tick's latch BEFORE this tick's contact
        // test. While it is set the entire attitude region is skipped: no
        // cyclic/spring, no airspeed aa3c0 / sideslip aa3e8 refresh, no yaw
        // integration, no speed/health noise draws - while the force and
        // integration path below still runs.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 20; // airborne - entry_contact must be false
        object.yaw = 0x1234_5678;
        object.pitch = 0x0100_0000;
        object.roll = 0x0200_0000;
        object.vz = 0x30000; // would refresh airspeed if the block ran
        let mut dynamics = HelicopterDynamics::default();
        dynamics.ground_contact_prev = true;
        dynamics.yaw_rate = 0x9e000;
        dynamics.airspeed = 0x1111;
        dynamics.sideslip = 0x2222;
        let mut frame = control_frame(0x80);
        frame.roll_cyclic = -40;
        frame.pitch_cyclic = 40;
        frame.pedal = 20;
        integrate_airframe(&mut object, &mut dynamics, &frame, 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert_eq!(object.yaw, 0x1234_5678, "latched tick must not integrate yaw");
        assert_eq!(object.pitch, 0x0100_0000, "pitch untouched by the gated block");
        assert_eq!(object.roll, 0x0200_0000, "roll untouched by the gated block");
        assert_eq!(
            dynamics.yaw_rate, 0x9e000,
            "the oracle writes no yaw_rate on an airborne latch tick - it keeps the last value"
        );
        assert_eq!(dynamics.airspeed, 0x1111, "aa3c0 stays stale - its write is inside the gate");
        assert_eq!(dynamics.sideslip, 0x2222, "aa3e8 stays stale");
        assert!(
            !dynamics.ground_contact_prev,
            "the airborne tick still clears the latch for next tick (004ac05f)"
        );
    }

    #[test]
    fn latch_clear_touchdown_keeps_integrated_yaw() {
        // The oracle's contact test runs AFTER the attitude block, and the
        // contact path (004ac1b3) never writes yaw - so on a touchdown tick
        // whose latch was clear at entry, the attitude block's
        // `yaw -= yaw_rate` step stands. Restoring entry yaw here erased
        // exactly one decayed-yaw_rate step, producing the permanent
        // 0x99100 yaw skew observed at the first liftoff settle.
        let table = SinTable::new();
        let mut object = heli();
        object.yaw = 0x1234_5678;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.yaw_rate = 0x9e000;
        dynamics.ground_contact_prev = false;
        // alt 0 <= contact plane 0xe57fc → the contact branch runs.
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        // yaw_rate decays once: 0x9e000 - (0x9e000 >> 5) = 0x99100.
        assert_eq!(
            object.yaw,
            0x1234_5678u32.wrapping_sub(0x99100),
            "touchdown tick keeps the attitude block's yaw step: yaw={:#x}",
            object.yaw
        );
        assert_eq!(dynamics.yaw_rate, 0x9e000, "contact path forces the ground yaw rate");
        assert!(dynamics.ground_contact_prev, "contact sets the latch for next tick");
    }

    #[test]
    fn water_contact_suppresses_land_clamp_and_damps_motion() {
        let upper_extent = cg_mission::position_units_for_feet(12);
        let mut object = heli();
        object.alt = 0;
        object.vx = 0x10000;
        object.vy = -0x10000;
        object.pitch = 0x0100_0000;
        object.roll = 0x0100_0000;
        let mut dynamics = HelicopterDynamics::default();
        // Keep the attitude/force producer lanes frozen so this regression
        // isolates the oracle water arm's own damping writes.
        dynamics.ground_contact_prev = true;

        integrate_water_tick(&mut object, &mut dynamics, 1, upper_extent);

        assert!(
            object.alt < 0,
            "water must not snap the airframe to the land contact plane: alt={:#x}",
            object.alt
        );
        assert!(
            !dynamics.ground_contact_prev,
            "nonfatal partial submersion leaves the contact latch clear"
        );
        assert_eq!(object.x, 0xf000, "water-damped horizontal velocity integrates before the normal tail");
        assert_eq!(object.vx, 0xef10, "water drag then ordinary integration damping compose exactly");
        assert!(
            object.vy > -0x10000,
            "the force tail must consume the water-damped vertical lane, not the stale entry value: vy={:#x}",
            object.vy
        );
        assert_eq!(object.pitch, 0x00fe_0000, "oracle 80d80 damps toward zero by 1/128");
        let roll = 0x0100_0000i32;
        let expected_roll = roll.wrapping_sub(roll.wrapping_sub(0x2d82d8) >> 7) as u32;
        assert_eq!(object.roll, expected_roll, "oracle 82d80 damps toward +0x2d82d8 by 1/128");
    }

    #[test]
    fn water_contact_full_submersion_zeroes_hull_before_integration() {
        let upper_extent = cg_mission::position_units_for_feet(12);
        let mut object = heli();
        object.alt = -upper_extent;
        object.vx = 0x1234;
        object.vy = -0x4000;
        let mut dynamics = HelicopterDynamics::default();

        integrate_water_tick(&mut object, &mut dynamics, 1, upper_extent);

        assert_eq!(object.hull, 0, "the oracle terminal water branch zeroes hull");
        assert!(dynamics.ground_contact_prev, "terminal submersion sets the contact latch");
        assert_eq!(object.alt, -upper_extent, "the terminal branch returns before integration");
        assert_eq!(object.vx, 0x1234, "the terminal branch returns before damping");
        assert_eq!(object.vy, -0x4000);
    }

    #[test]
    fn water_contact_cadenced_hull_loss_sets_latch_only_when_fatal() {
        let upper_extent = cg_mission::position_units_for_feet(12);
        let mut object = heli();
        object.alt = 0;
        object.hull = 2;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.ground_contact_prev = true;

        integrate_water_tick(&mut object, &mut dynamics, 16, upper_extent);
        assert_eq!(object.hull, 1, "partial submersion removes one hull point every sixteen ticks");
        assert!(!dynamics.ground_contact_prev, "nonfatal cadence damage leaves the latch clear");

        object.hull = 1;
        integrate_water_tick(&mut object, &mut dynamics, 16, upper_extent);
        assert_eq!(object.hull, 0);
        assert!(dynamics.ground_contact_prev, "fatal cadence damage sets the death-contact latch");
    }

    #[test]
    fn vertical_velocity_stays_bounded() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 20;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        run(&mut object, &mut dynamics, &control_frame(0x80), 1800, &table);
        assert!(
            object.vy.abs() < 0x80000 * 4,
            "vertical runaway: vy={:#x} alt={:#x}",
            object.vy, object.alt
        );
    }

    #[test]
    fn neutral_collective_roughly_hovers_at_altitude() {
        // the gravity calibration test: at high altitude with full rotor,
        // neutral collective should be near hover - the spec's -0x555
        // inference predicts lift/2 ≈ 701 vs gravity ≈ -700. Whatever the
        // byte truth, the system must not plummet or balloon.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 100; // high - at the agl cap
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        let start_alt = object.alt;
        run(&mut object, &mut dynamics, &control_frame(0x80), 600, &table);
        let drift = (object.alt - start_alt).abs();
        assert!(
            drift < 0x80000 * 30,
            "neutral collective should roughly hover: drift={:#x} alt={:#x}",
            drift, object.alt
        );
    }

    #[test]
    fn negative_sideslip_drag_opposes_negative_lateral_velocity() {
        // Regression for the lateral runaway: at yaw zero, -x motion has a
        // negative sideslip sine. The oracle's signed `imul` therefore makes
        // the drag force positive (toward zero velocity). Treating the same
        // product as unsigned instead produces a negative same-direction
        // force and positive-feedback acceleration.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 80;
        object.vx = -0x10000;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        dynamics.rotor_moving = false;
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert!(
            object.vx > -0x10000,
            "negative lateral velocity must be dragged back toward zero: vx={:#x}",
            object.vx
        );

        let mut object = heli();
        object.alt = 0x80000 * 80;
        object.vx = 0x10000;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        dynamics.rotor_moving = false;
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert!(
            object.vx < 0x10000,
            "positive lateral velocity must be dragged back toward zero: vx={:#x}",
            object.vx
        );
    }

    #[test]
    fn sideslip_drag_uses_signed_high32_shift5_or_7_then_negate() {
        // Byte site 004ac804 is `imul`, not `mul`: equal-and-opposite
        // sideslip signs must produce equal-and-opposite drag forces.
        assert_eq!(sideslip_drag_force(0x4000_0000, 0x100000, 0), -0x2000);
        assert_eq!(sideslip_drag_force(-0x4000_0000, 0x100000, 0), 0x2000);
        // The same site loads shift 7 and skips `sub cl,2` when control
        // byte 7 bit 8 is set; otherwise the shift is 5.
        assert_eq!(sideslip_drag_force(0x4000_0000, 0x100000, 8), -0x800);
        assert_eq!(sideslip_drag_force(-0x4000_0000, 0x100000, 8), 0x800);
    }

    #[test]
    fn high_altitude_prologue_damps_only_upward_velocity() {
        let table = SinTable::new();
        let one_tick = |alt: i64, vy: i64| {
            let mut object = heli();
            object.alt = alt;
            object.vy = vy;
            let mut dynamics = HelicopterDynamics::default();
            dynamics.rotor_rail = 0x4000_0000;
            dynamics.rotor_out = 0x4000_0000;
            run(&mut object, &mut dynamics, &control_frame(0x80), 1, &table);
            object.vy
        };
        let below = one_tick(0x5e00000 - 0x1000, 0x10000);
        let above = one_tick(0x6e00000, 0x10000);
        assert!(above < below, "upward velocity receives altitude-excess damping: below={below:#x} above={above:#x}");
        let down_below = one_tick(0x5e00000 - 0x1000, -0x10000);
        let down_above = one_tick(0x6e00000, -0x10000);
        assert_eq!(down_above, down_below, "downward velocity is outside the oracle high-altitude branch");
    }

    #[test]
    fn vertical_stabilizer_holds_altitude_with_centred_stick() {
        // bit 0x20 mode: centred collective byte (0x80) → target frozen,
        // PD controller drives lift. IMPORTANT OPERATING FACT discovered
        // in validation: clearance saturates at 0x42aa9a (~8 cells), so
        // the stabiliser is inherently a LOW-ALTITUDE assist - above the
        // cap the controller sees zero error. Test in its real operating
        // region: hand off at 4 cells, centred stick, verify tight hold.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 4;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        // realistic handoff: manual ticks so target tracks the real agl
        run(&mut object, &mut dynamics, &control_frame(0x80), 60, &table);
        let start = object.alt;
        let mut frame = control_frame(0x80);
        frame.control_flags = 0x20;
        run(&mut object, &mut dynamics, &frame, 1800, &table);
        let drift = (object.alt - start).abs();
        assert!(
            drift < 0x80000 * 2,
            "stabiliser must hold altitude: drift={:#x} alt={:#x} coll_eff={:#x}",
            drift, object.alt, dynamics.collective_eff
        );
    }

    #[test]
    fn vertical_stabilizer_climbs_while_stick_raised() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 30;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        // realistic handoff: manual ticks first so target tracks agl,
        // then engage the stabiliser with the stick raised
        object.alt = 0x80000 * 5;
        run(&mut object, &mut dynamics, &control_frame(0x80), 60, &table);
        let start = object.alt;
        let mut frame = control_frame(0xc0); // maximum in-band stabilizer deflection
        frame.control_flags = 0x20;
        run(&mut object, &mut dynamics, &frame, 600, &table);
        assert!(
            object.alt > start,
            "raised stick must climb: alt={:#x} start={:#x}",
            object.alt, start
        );
    }

    #[test]
    fn probe_tap_then_centre() {
        // replicates the user symptom: stabilised mode, brief stick tap,
        // then centre - trace what the controller does. DIAGNOSTIC.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 4;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        // handoff in manual so target tracks agl
        run(&mut object, &mut dynamics, &control_frame(0x80), 60, &table);
        eprintln!("handoff: alt={:#x} target={:#x} agl={:#x}", object.alt, dynamics.target, dynamics.agl);
        let mut frame = control_frame(0x80);
        frame.control_flags = 0x20;
        for tick in 0..600i64 {
            // 12-tick tap of full-up at t=60
            frame.collective = if (60..72).contains(&tick) { 0xc0 } else { 0x80 };
            let mut dynamics_state = dynamics;
            integrate_airframe(&mut object, &mut dynamics_state, &frame, tick, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            dynamics = dynamics_state;
            if tick % 30 == 0 || (60..90).contains(&tick) {
                eprintln!(
                    "t={:3} alt={:#010x} vy={:#010x} target={:#010x} agl={:#010x} coll_eff={:#x}",
                    tick, object.alt, object.vy, dynamics.target, dynamics.agl, dynamics.collective_eff
                );
            }
        }
    }

    #[test]
    fn cyclic_pitch_produces_forward_motion() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        let mut frame = control_frame(0x90);
        frame.pitch_cyclic = -40; // forward/nose-down cyclic - negative oracle byte direction
        run(&mut object, &mut dynamics, &frame, 600, &table);
        assert!(
            object.vz < 0,
            "forward cyclic at yaw zero must accelerate physical-forward (-z): vx={} vz={} pitch={:#x}",
            object.vx, object.vz, object.pitch
        );
        assert!(
            object.vz.abs() > object.vx.abs() * 8,
            "forward cyclic response must be predominantly longitudinal: vx={} vz={} pitch={:#x}",
            object.vx, object.vz, object.pitch
        );
    }

    #[test]
    fn fantail_is_pure_yaw_with_zero_roll_pitch_coupling() {
        // Spec §4.3/§7: byte 2 enters only the yaw-rate equation. With a
        // centred attitude, pedal input must not create pitch or roll -
        // the post-yaw attitude rotation of a zero pitch/roll pair is
        // exactly zero.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        let mut frame = control_frame(0x80);
        frame.pedal = 100;
        run(&mut object, &mut dynamics, &frame, 120, &table);
        assert_eq!(object.pitch, 0, "pedal must not pitch: {:#x}", object.pitch);
        assert_eq!(object.roll, 0, "pedal must not roll: {:#x}", object.roll);
        assert_ne!(object.yaw, 0, "pedal must yaw");
        // direct pedal term sign/magnitude on the first tick: no
        // weathervane (no airspeed), no prior yaw rate → W = 100*0xe00.
        let mut second_object = heli();
        second_object.alt = 0x80000 * 50;
        let mut second_dynamics = HelicopterDynamics::default();
        second_dynamics.rotor_rail = 0x4000_0000;
        second_dynamics.rotor_out = 0x4000_0000;
        run(&mut second_object, &mut second_dynamics, &frame, 1, &table);
        assert_eq!(second_dynamics.yaw_rate, 100 * 0xe00, "byte-exact ΔW_pedal");
    }

    #[test]
    fn lateral_cyclic_has_no_direct_yaw_coupling() {
        // Spec §4.1/§7: byte 0 writes only the roll-attitude state. At
        // rest (no airspeed → no weathervane), pure lateral cyclic must
        // leave the yaw-rate state exactly zero.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        let mut frame = control_frame(0x80);
        frame.roll_cyclic = 100;
        run(&mut object, &mut dynamics, &frame, 30, &table);
        assert_eq!(dynamics.yaw_rate, 0, "no byte0→yaw term may exist");
        assert_ne!(object.roll, 0, "lateral cyclic must roll");
        // byte-exact first-tick roll write: R -= byte0*0x18000, then the
        // spring R -= 5*(R>>8)
        let mut second_object = heli();
        second_object.alt = 0x80000 * 50;
        let mut second_dynamics = HelicopterDynamics::default();
        second_dynamics.rotor_rail = 0x4000_0000;
        second_dynamics.rotor_out = 0x4000_0000;
        run(&mut second_object, &mut second_dynamics, &frame, 1, &table);
        let r_after_input = -100 * 0x18000;
        let expected = r_after_input - 5 * (r_after_input >> 8);
        // the zero-yaw attitude rotation is a near-identity transform with
        // sine-table rounding, so compare against the pre-rotation value
        // with a narrow tolerance rather than bitwise
        let actual = second_object.roll as i32;
        assert!(
            (actual - expected).abs() < 0x1000,
            "roll channel: actual={actual:#x} expected≈{expected:#x}"
        );
        assert!(actual < 0, "positive byte0 keys subtract from R");
    }

    #[test]
    fn fantail_mixing_assist_clamps_to_signed_byte() {
        use crate::config::{FlightModel, PilotAssists};
        let mut assists = PilotAssists::oracle();
        assists.fantail_mix_cyclic = true;
        let raw_input = RawControlInput {
            roll_cyclic: 100,
            pitch_cyclic: 0,
            pedal: 100,
            collective: 0x80,
            right_shift_held: false,
            altitude_lock: false,
        };
        let frame = process_controls(raw_input, FlightModel::Advanced, &assists, 0);
        assert_eq!(frame.pedal, 0x7f, "mixed pedal clamps at +0x7f");
        let raw_input_negative = RawControlInput { pedal: -100, ..raw_input };
        let frame = process_controls(raw_input_negative, FlightModel::Advanced, &assists, 0);
        assert_eq!(frame.pedal, 0, "100 + -100 = 0 inside the clamp");
        let off = PilotAssists::oracle();
        let frame = process_controls(raw_input, FlightModel::Advanced, &off, 0);
        assert_eq!(frame.pedal, 100, "no mixing without the assist bit");
    }

    #[test]
    fn limit_cyclic_range_scales_and_right_shift_reverses() {
        use crate::config::{FlightModel, PilotAssists};
        let mut assists = PilotAssists::oracle();
        assists.limit_cyclic_range = true;
        let raw_input = RawControlInput {
            roll_cyclic: 0x40,
            pitch_cyclic: -0x40,
            pedal: 0x40,
            collective: 0x80,
            right_shift_held: false,
            altitude_lock: false,
        };
        let frame = process_controls(raw_input, FlightModel::Advanced, &assists, 0);
        assert_eq!(frame.roll_cyclic, (0x40 * 3) >> 3);
        assert_eq!(frame.pitch_cyclic, (-0x40 * 3) >> 3);
        assert_eq!(frame.pedal, 0x40, "byte 2 is not scaled");
        // Right Shift momentarily reverses the limiter
        let overridden = RawControlInput { right_shift_held: true, ..raw_input };
        let frame = process_controls(overridden, FlightModel::Advanced, &assists, 0);
        assert_eq!(frame.roll_cyclic, 0x40, "override restores full range");
    }

    #[test]
    fn easy_and_advanced_differ_in_response_assists_and_overtorque() {
        use crate::config::{FlightModel, PilotAssists};
        let off = PilotAssists::from_bits(0);
        let raw_input = RawControlInput {
            roll_cyclic: 0,
            pitch_cyclic: 0,
            pedal: 0,
            collective: 0xff,
            right_shift_held: false,
            altitude_lock: false,
        };
        // Advanced: byte7 bit 0x08 set, no forced byte6 assists, no cap
        let adv = process_controls(raw_input, FlightModel::Advanced, &off, 0x200);
        assert_eq!(adv.response_flags & 0x08, 0x08);
        assert_eq!(adv.control_flags & 0x60, 0);
        assert_eq!(adv.collective, 0xff, "uncapped without the assist bit");
        // Easy: byte7 bit clear, byte6 bits 0x20/0x40 forced, unconditional
        // overtorque cap at stress >= 0x190
        let easy = process_controls(raw_input, FlightModel::Easy, &off, 0x200);
        assert_eq!(easy.response_flags & 0x08, 0);
        assert_eq!(easy.control_flags & 0x60, 0x60);
        assert_eq!(easy.collective, 0xcc, "Easy caps overtorque collective");
        // Advanced with the cfg bit caps too; below the stress threshold
        // neither caps
        let mut cap = PilotAssists::from_bits(0);
        cap.limit_collective_overtorque = true;
        let adv_cap = process_controls(raw_input, FlightModel::Advanced, &cap, 0x200);
        assert_eq!(adv_cap.collective, 0xcc);
        let low_stress = process_controls(raw_input, FlightModel::Easy, &off, 0x18f);
        assert_eq!(low_stress.collective, 0xff, "cap starts at stress 0x190");
    }

    #[test]
    fn easy_mask_is_exactly_the_five_assist_bits() {
        use crate::config::PilotAssists;
        assert_eq!(PilotAssists::EASY_MASK, 0x3b);
        let all = PilotAssists::from_bits(PilotAssists::EASY_MASK);
        assert!(all.fantail_mix_cyclic);
        assert!(all.limit_cyclic_range);
        assert!(all.limit_collective_overtorque);
        assert!(all.hover_hold);
        assert!(all.vertical_stabilizer);
    }

    /// Reference evaluation of the byte-decoded attitude/yaw equations in
    /// flight-controls-spec §4-§5. This deliberately restates the oracle
    /// ordering instead of calling `integrate_airframe`'s implementation.
    fn attitude_yaw_reference(
        initial_pitch: i32,
        initial_roll: i32,
        initial_yaw: u32,
        initial_yaw_rate: i32,
        roll_input: i32,
        pitch_input: i32,
        pedal_input: i32,
        weathervane: i32,
        sin: impl Fn(u32) -> i32,
        cos: impl Fn(u32) -> i32,
    ) -> (i32, i32, u32, i32) {
        let mut roll = initial_roll.wrapping_add(roll_input.wrapping_mul(-0x18000));
        roll = roll.wrapping_sub((roll >> 8).wrapping_mul(5));
        let mut pitch = initial_pitch.wrapping_add(pitch_input.wrapping_mul(0x18000));
        let banked_pitch_product =
            sin(roll as u32) as i64 * pitch_input.wrapping_mul(0x30000) as i64;
        let mut yaw_rate = initial_yaw_rate.wrapping_sub((banked_pitch_product >> 0x26) as i32);
        pitch = pitch.wrapping_sub((pitch >> 8).wrapping_mul(5));
        let yaw_rate_sum = weathervane.wrapping_add(yaw_rate);
        yaw_rate = yaw_rate_sum - (yaw_rate_sum >> 5) + pedal_input.wrapping_mul(0xe00);
        let yaw = initial_yaw.wrapping_sub(yaw_rate as u32);
        let yaw_step_angle = (-yaw_rate).wrapping_add(0x400000) as u32;
        let pitch_snapshot = pitch;
        let roll_snapshot = roll;
        pitch = (signed_high_product(pitch_snapshot, cos(yaw_step_angle)) - signed_high_product(roll_snapshot, sin(yaw_step_angle))) * 2;
        pitch = pitch.clamp(-2_013_265_920, 2_013_265_920);
        roll = (signed_high_product(roll_snapshot, cos(yaw_step_angle)) + signed_high_product(pitch_snapshot, sin(yaw_step_angle))) * 2;
        roll = roll.clamp(-1_879_048_192, 1_879_048_192);
        (pitch, roll, yaw, yaw_rate)
    }

    fn oracle_airspeed_reference(velocity_x: i32, velocity_z: i32) -> i32 {
        let half_x = velocity_x >> 1;
        let half_z = velocity_z >> 1;
        let abs_x = half_x ^ (half_x >> 31);
        let abs_z = half_z ^ (half_z >> 31);
        abs_x.max(abs_z).wrapping_add((abs_x.min(abs_z) >> 4).wrapping_mul(5)).wrapping_mul(2)
    }

    fn weathervane_reference(sideslip: u32, airspeed: i32, cos: impl Fn(u32) -> i32) -> i32 {
        let cos_sideslip = cos(sideslip);
        let gate_magnitude = cos_sideslip ^ (cos_sideslip >> 31);
        if unsigned_high_product(gate_magnitude, airspeed) <= 0x2ff8 {
            return 0;
        }
        let mut wrapped = sideslip.wrapping_add(0x40000000);
        if wrapped > 0x80000000 {
            wrapped = wrapped.wrapping_sub(0x80000000);
        }
        let angular_error = wrapped.wrapping_sub(0x40000000) as i32;
        signed_high_product(angular_error, airspeed.wrapping_mul(-0x14))
    }

    #[test]
    fn attitude_yaw_and_weathervane_match_independent_spec_reference() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        object.pitch = 0x0100_0000;
        object.roll = 0x00c0_0000u32;
        object.yaw = 0x1234_5678;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        dynamics.yaw_rate = 0x1234;
        let mut frame = control_frame(0x80);
        frame.roll_cyclic = 20;
        frame.pitch_cyclic = 30;
        integrate_airframe(&mut object, &mut dynamics, &frame, 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        let (pitch, roll, yaw, yaw_rate) = attitude_yaw_reference(
            0x0100_0000,
            0x00c0_0000,
            0x1234_5678,
            0x1234,
            20,
            30,
            0,
            0,
            |angle| table.sin(angle),
            |angle| table.cos(angle),
        );
        assert_eq!(dynamics.yaw_rate, yaw_rate, "byte-exact yaw-rate ordering/sign");
        assert_eq!(object.yaw, yaw, "byte-exact negative yaw integration");
        assert_eq!(object.pitch as i32, pitch, "post-yaw pitch transport");
        assert_eq!(object.roll as i32, roll, "post-yaw roll transport");
    }

    #[test]
    fn oracle_velocity_angle_uses_positive_longitudinal_basis() {
        // FUN_00453c63's octant base table at 00453cfc is byte-witnessed as
        // +90°, 0, -90°, 0, +90°, 180°, -90°, -180°. In the input order
        // (vx,vz) this makes +z angle zero and +x angle +90°: the positive
        // longitudinal/aft basis, not physical-forward bearing.
        assert_eq!(bearing_angle(0, 0x10000), 0);
        assert_eq!(bearing_angle(0x10000, 0), 0x4000_0000);
        assert_eq!(bearing_angle(0, -0x10000), 0x8000_0000);
        assert_eq!(bearing_angle(-0x10000, 0), 0xc000_0000);

        // Straight physical-forward flight at yaw zero is therefore the
        // half-circle in aa3e8. Flipping that domain mirror-inverts the signs
        // of both sideways drag and the speed/pitch lift coupling.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        object.vz = -0x10000;
        let mut dynamics = HelicopterDynamics::default();
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        // The byte-witnessed octant base table is off by one in four of its
        // entries: pure-aft velocity yields 0x7fffffff, not the idealized
        // 0x80000000.
        assert_eq!(dynamics.sideslip, 0x7fff_ffff);
    }

    #[test]
    fn velocity_direction_is_correct_for_x_dominant_sideways_flight() {
        // The former sideslip helper measured only the minor-axis arctangent
        // and never reflected across the dominant axis: an almost pure +x
        // velocity came out as a small positive angle rather than almost
        // +90°. That made the weathervane chase a false velocity direction
        // exactly in the sideways-motion regime entered while banked.
        let angle = bearing_angle(0x10000, 0x1000);
        assert!(
            angle > 0x3800_0000 && angle < 0x4000_0000,
            "+x-dominant velocity must be near +90°, got {angle:#x}"
        );
        let mirrored = bearing_angle(-0x10000, 0x1000);
        assert!(
            mirrored > 0xc000_0000 && mirrored < 0xc800_0000,
            "-x-dominant velocity must be near -90°, got {mirrored:#x}"
        );
    }

    #[test]
    fn weathervane_is_negative_feedback_toward_velocity_direction() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        // Mostly forward flight with a positive-x lateral component. At yaw
        // zero the velocity direction is therefore positive in the oracle's
        // full-circle angle domain.
        object.vx = 0x1000;
        object.vz = 0x10000;
        object.yaw = 0;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        let frame = control_frame(0x80);
        let side = bearing_angle(object.vx as i32, object.vz as i32).wrapping_sub(object.yaw);
        let reference_airspeed = oracle_airspeed_reference(object.vx as i32, object.vz as i32);
        assert_eq!(reference_airspeed, 0x10500, "diagonal helper is max plus five-sixteenths min, doubled");
        let reference_vane = weathervane_reference(side, reference_airspeed, |angle| table.cos(angle));
        assert!(reference_vane < 0, "positive velocity-direction error must produce negative W torque");
        integrate_airframe(&mut object, &mut dynamics, &frame, 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        let yaw_rate_sum = reference_vane;
        let expected_w = yaw_rate_sum - (yaw_rate_sum >> 5);
        assert_eq!(dynamics.yaw_rate, expected_w, "weathervane magnitude/damping byte equation");
        assert_eq!(dynamics.airspeed, reference_airspeed, "FUN_00453c63 magnitude equation");
        assert!(object.yaw > 0, "Y -= W rotates the nose toward positive velocity angle");
    }

    #[test]
    fn forward_flight_lateral_drag_opposes_lateral_velocity() {
        // With rotor lift absent the only horizontal airflow term is the
        // byte-decoded initial sideslip drag. In straight mostly-forward
        // flight (-z) with a positive-x perturbation, aa3e8 is just below the
        // positive-longitudinal half-circle; its sine is positive and the
        // oracle's negated drag term must push vx back toward zero.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 50;
        object.vx = 0x1000;
        object.vz = -0x10000;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0;
        dynamics.rotor_out = 0;
        dynamics.rotor_moving = false;
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0), 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert!(
            object.vx < 0x1000,
            "lateral drag must oppose +vx in forward flight, not anti-damp it: vx={:#x}",
            object.vx
        );
        assert!(
            object.vx < 0x1000 - 0x40,
            "the sideslip term must be materially stronger than integer velocity damping alone: vx={:#x}",
            object.vx
        );
    }

    #[test]
    fn centered_stick_hoverhold_uses_stronger_horizontal_damping() {
        let table = SinTable::new();
        let run_once = |hover_bit: i32| -> (i64, i64, i32) {
            let mut object = heli();
            object.alt = 0x80000 * 50;
            object.vx = 0x1000;
            object.vz = 0x1000;
            let mut dynamics = HelicopterDynamics::default();
            dynamics.rotor_rail = 0x4000_0000;
            dynamics.rotor_out = 0x4000_0000;
            let mut frame = control_frame(0x80);
            frame.control_flags = hover_bit;
            frame.response_flags = 0;
            integrate_airframe(&mut object, &mut dynamics, &frame, 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            (object.vx, object.vz, dynamics.airspeed)
        };
        let without = run_once(0);
        let with = run_once(0x40);
        assert_eq!(with.2, 0x1500, "oracle diagonal airspeed keeps this below the hover gate");
        assert!(
            with.0.abs() < without.0.abs() && with.1.abs() < without.1.abs(),
            "centred-stick bit must materially increase low-speed horizontal damping: without={without:?} with={with:?}"
        );
    }

    #[test]
    fn bank_release_numeric_trace() {
        // Numeric harness for the reported release behavior: established
        // forward flight, full right-bank input for 60 ticks, then centred
        // cyclic for 240 ticks. The trace is intentionally printed so the
        // same scenario can be compared against future oracle captures.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 80;
        object.vz = -0x9000;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        let mut frame = control_frame(0x80);
        frame.control_flags = 0x40; // centred-stick horizontal damping assist
        frame.response_flags = 0; // Easy stronger-response mode
        frame.roll_cyclic = 100;
        let mut rows = Vec::new();
        for tick in 0..300i64 {
            if tick == 60 {
                frame.roll_cyclic = 0;
            }
            let byte0 = frame.roll_cyclic;
            integrate_airframe(&mut object, &mut dynamics, &frame, tick, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            if tick % 10 == 0 || tick == 59 || tick == 60 {
                rows.push((tick, byte0, object.roll as i32, dynamics.yaw_rate, object.yaw, object.vx, object.vz, dynamics.airspeed));
                eprintln!(
                    "bank-release t={:3} byte0={:4} R={:#010x} W={:#010x} Y={:#010x} vx={:#x} vz={:#x} air={:#x}",
                    tick, byte0, object.roll as i32, dynamics.yaw_rate, object.yaw, object.vx, object.vz, dynamics.airspeed
                );
            }
        }
        let at_release = rows.iter().find(|row| row.0 == 60).copied().unwrap();
        let final_row = rows.last().copied().unwrap();
        assert_eq!(final_row.1, 0, "control byte 0 must remain centred after release");
        assert!(
            final_row.2.abs() < at_release.2.abs(),
            "attitude spring must reduce roll after release: release={:#x} final={:#x}",
            at_release.2, final_row.2
        );
        let peak_w_after_release = rows
            .iter()
            .filter(|row| row.0 >= 60)
            .map(|row| row.3.abs())
            .max()
            .unwrap();
        assert!(
            final_row.3.abs() < peak_w_after_release,
            "yaw rate must be decaying from its post-release peak once cyclic centres: peak={:#x} final={:#x}",
            peak_w_after_release, final_row.3
        );
    }

    #[test]
    fn forward_cyclic_pulse_numeric_trace() {
        // Reproduction harness for the longitudinal runaway report: stable
        // hover handoff, a short forward-cyclic pulse, then centred cyclic.
        // Oracle bytes define forward cyclic as the negative byte direction;
        // yaw zero faces physical-forward -z in the canonical frame.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 80;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        dynamics.rotor_moving = false;
        // settle first so the pulse starts from a near-hover state
        run(&mut object, &mut dynamics, &control_frame(0x80), 120, &table);
        let mut frame = control_frame(0x80);
        frame.control_flags = 0x60; // Easy assists: vertical stabilizer + hover hold
        frame.response_flags = 0; // Easy stronger damping
        let mut rows = Vec::new();
        for tick in 0..360i64 {
            frame.pitch_cyclic = if tick < 60 { -127 } else { 0 };
            integrate_airframe(&mut object, &mut dynamics, &frame, tick, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            if tick % 20 == 0 || tick == 29 || tick == 30 {
                let pitch_deg = (object.pitch as i32) as f64 * 360.0 / 4294967296.0;
                let side_deg = (dynamics.sideslip as i32) as f64 * 360.0 / 4294967296.0;
                rows.push((tick, object.vx, object.vz, object.pitch as i32, dynamics.airspeed, dynamics.sideslip));
                eprintln!(
                    "cyclic-pulse t={:3} vx={:9} vz={:9} air={:#07x} pitch={:#010x} ({:7.2}deg) side={:#010x} ({:7.2}deg) lift={:#x}",
                    tick, object.vx, object.vz, dynamics.airspeed, object.pitch, pitch_deg, dynamics.sideslip, side_deg, dynamics.lift_inst
                );
            }
        }
        let peak_speed_after_pulse = rows
            .iter()
            .filter(|row| row.0 >= 30)
            .map(|row| (((row.1 * row.1 + row.2 * row.2) as f64).sqrt()) as i64)
            .fold(0i64, i64::max);
        let final_speed = ((object.vx * object.vx + object.vz * object.vz) as f64).sqrt() as i64;
        eprintln!(
            "cyclic-pulse summary: peak_after_pulse={} final={} ratio={:.3}",
            peak_speed_after_pulse,
            final_speed,
            final_speed as f64 / peak_speed_after_pulse.max(1) as f64
        );
        assert!(
            final_speed < peak_speed_after_pulse,
            "after cyclic centres, horizontal speed must peak then decay toward trim: peak={} final={}",
            peak_speed_after_pulse,
            final_speed
        );
        assert!(
            object.vx.abs() < 0x400,
            "straight longitudinal pulse must not manufacture lateral velocity through anti-damping: vx={:#x}",
            object.vx
        );
    }

    #[test]
    fn high_speed_centered_stick_numeric_trace() {
        // Byte-exact overspeed forcing audit: start already inside the strong
        // high-speed branch in straight physical-forward flight, centred cyclic.
        // The oracle's subtractive nose-down bias is large, but horizontal
        // damping and the positive-longitudinal sideslip coupling must keep
        // the state bounded rather than exponentially accelerating.
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0x80000 * 100;
        object.vz = -0x39902;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0x4000_0000;
        dynamics.rotor_out = 0x4000_0000;
        dynamics.rotor_moving = false;
        let mut frame = control_frame(0x80);
        frame.control_flags = 0x60;
        frame.response_flags = 0;
        for tick in 0..360i64 {
            integrate_airframe(&mut object, &mut dynamics, &frame, tick, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            if tick % 20 == 0 {
                let pitch_deg = (object.pitch as i32) as f64 * 360.0 / 4294967296.0;
                eprintln!(
                    "overspeed t={:3} vx={:9} vz={:9} air={:#07x} pitch={:7.2}deg side={:#010x} lift={:#x}",
                    tick, object.vx, object.vz, dynamics.airspeed, pitch_deg, dynamics.sideslip, dynamics.lift_inst
                );
            }
        }
        let final_speed = ((object.vx * object.vx + object.vz * object.vz) as f64).sqrt() as i64;
        eprintln!("overspeed summary: initial=0x39902 final={} ({:#x})", final_speed, final_speed);
        assert!(
            final_speed < 0x39902,
            "centred-stick overspeed must decay below its initial magnitude, not run away: final={final_speed:#x}"
        );
        assert!(
            object.vx.abs() < 0x1000,
            "straight-flight overspeed must not manufacture lateral velocity: vx={:#x}",
            object.vx
        );
    }

    // ---- damage model tests (damage-model spec §4.2/§5.2/§6, collision
    // spec §4.1) - constants are byte-verified oracle values.

    /// Force the deterministic rng_state stream into a state whose next low three
    /// bits are nonzero, so directional-hit tests never take the 1/8
    /// no-subsystem-damage outcome accidentally.
    fn rng_state_without_zero_low3() -> u32 {
        let mut seed = 0x2545f491u32;
        loop {
            let mut probe = seed;
            let draw = next_rng(&mut probe);
            if draw & 7 != 0 {
                return seed;
            }
            seed = seed.wrapping_add(1);
        }
    }

    #[test]
    fn directional_hit_front_sector_damages_avionics() {
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rng = rng_state_without_zero_low3();
        // bearing equal to yaw → relative bearing 0 → front sector, aa4b0.
        // payload 4 scales to (4+3)>>1 = 3.
        apply_directional_hit(&mut dynamics, 0x1000_0000, 0x1000_0000, 4, 1);
        assert_eq!(dynamics.avionics_health, 10 - 3);
        assert_eq!(dynamics.rotor_health, 10, "front hits must not touch the rotor");
        assert_eq!(dynamics.engine_health, 10, "front hits must not touch the engine");
    }

    #[test]
    fn directional_hit_rear_sector_damages_engine() {
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rng = rng_state_without_zero_low3();
        // half-circle relative bearing (180°) → rear sector, aa460.
        apply_directional_hit(&mut dynamics, 0, 0x8000_0000, 4, 1);
        assert_eq!(dynamics.engine_health, 10 - 3);
        assert_eq!(dynamics.rotor_health, 10);
        assert_eq!(dynamics.avionics_health, 10);
    }

    #[test]
    fn directional_hit_side_sectors_damage_rotor() {
        for bearing in [0x4000_0000u32, 0xc000_0000u32] {
            let mut dynamics = HelicopterDynamics::default();
            dynamics.rng = rng_state_without_zero_low3();
            apply_directional_hit(&mut dynamics, 0, bearing, 4, 1);
            assert_eq!(dynamics.rotor_health, 10 - 3, "90°/270° hits must strike the rotor");
            assert_eq!(dynamics.engine_health, 10);
            assert_eq!(dynamics.avionics_health, 10);
        }
    }

    #[test]
    fn directional_hit_payload_scaling_is_ceil_half() {
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rng = rng_state_without_zero_low3();
        apply_directional_hit(&mut dynamics, 0, 0, 3, 1);
        // (3+3)>>1 = 3 - ceil(3/2)
        assert_eq!(dynamics.avionics_health, 10 - 3);
        let mut second_dynamics = HelicopterDynamics::default();
        second_dynamics.rng = rng_state_without_zero_low3();
        apply_directional_hit(&mut second_dynamics, 0, 0, 15, 1);
        // (15+3)>>1 = 9 - rocket payload 15 strips nearly all of one system
        assert_eq!(second_dynamics.avionics_health, 10 - 9);
    }

    #[test]
    fn directional_hit_one_in_eight_outcome_damages_stability_cell() {
        // Oracle branch 004aaabb: random low bits zero do not skip damage;
        // they subtract (payload+4)>>2 from aa500 instead of a directional slot.
        let mut dynamics = HelicopterDynamics::default();
        apply_directional_hit(&mut dynamics, 0, 0, 15, 8);
        assert_eq!(dynamics.stability_health, 10 - ((15 + 4) >> 2));
        assert_eq!(dynamics.avionics_health, 10, "1/8 branch bypasses directional slots");
        assert_eq!(dynamics.rotor_health, 10);
        assert_eq!(dynamics.engine_health, 10);
    }

    #[test]
    fn directional_hit_stores_relative_bearing() {
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rng = rng_state_without_zero_low3();
        apply_directional_hit(&mut dynamics, 0x2000_0000, 0x6000_0000, 2, 1);
        assert_eq!(dynamics.last_hit_bearing, 0x4000_0000);
    }

    #[test]
    fn rotor_output_health_scaling_matches_spec_table() {
        // damage-model spec §6.1: 100% at 6+, 75% at 1–5, 56.25% at <= 0.
        let table = SinTable::new();
        for (health, expected_pct_x100) in [(10i32, 100i32), (6, 100), (5, 75), (1, 75), (0, 56), (-2, 56)] {
            let mut object = heli();
            object.alt = 0x80000 * 50;
            let mut dynamics = HelicopterDynamics::default();
            dynamics.rotor_rail = 0x4000_0000;
            dynamics.rotor_health = health;
            // tick 0 is a latch tick (tick & 7 == 0)
            integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            let pct = (dynamics.rotor_out as i64 * 100 / 0x4000_0000) as i32;
            assert!(
                (pct - expected_pct_x100).abs() <= 1,
                "health {health}: rotor {pct}% expected ≈{expected_pct_x100}%"
            );
        }
    }

    #[test]
    fn pedal_authority_halves_and_biases_with_engine_damage() {
        // damage-model spec §6.2: health <= 5 halves the pedal (arithmetic
        // shift); <= 0 additionally subtracts 0x14 before scaling.
        let table = SinTable::new();
        let run_once = |health: i32| -> i32 {
            let mut object = heli();
            object.alt = 0x80000 * 50;
            let mut dynamics = HelicopterDynamics::default();
            dynamics.rotor_rail = 0x4000_0000;
            dynamics.rotor_out = 0x4000_0000;
            dynamics.engine_health = health;
            let mut frame = control_frame(0x80);
            frame.pedal = 100;
            integrate_airframe(&mut object, &mut dynamics, &frame, 0, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
            dynamics.yaw_rate
        };
        assert_eq!(run_once(10), 100 * 0xe00, "healthy: full pedal");
        assert_eq!(run_once(5), 50 * 0xe00, "degraded: halved pedal");
        assert_eq!(run_once(0), (50 - 0x14) * 0xe00, "failed: halved then -0x14 bias");
    }

    #[test]
    fn hard_landing_damage_matches_byte_verified_arithmetic() {
        // collision spec §4.1: impact = vy + (-1552) + raw_lift; with gear
        // deployed the allowance is 0xc71c; hull_delta = ((impact +
        // allowance) >> 8) - 1 (negative), added to hull, and hull_delta
        // >> 1 added to gear health.
        let table = SinTable::new();
        let mut object = heli();
        // parked on the contact plane falling at a hard but survivable rate
        object.alt = 0xe57fc; // contact plane for terrain 0 with initial gear offset
        object.vy = -0x20000; // fast descent - well past the allowance
        object.hull = 500;
        let mut dynamics = HelicopterDynamics::default();
        dynamics.rotor_rail = 0;
        dynamics.rotor_out = 0;
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0), 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert!(object.hull < 500, "hard impact must cost hull, got {}", object.hull);
        assert!(dynamics.gear_health < 10, "gear health must absorb half the impact");
        assert!(object.alive, "destruction is the sim state machine's job, not caseD's");
        assert_eq!(object.vy, 0, "negative impact zeroes vertical velocity");
    }

    #[test]
    fn soft_landing_within_allowance_costs_nothing() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0xe57fc;
        object.vy = -100; // gentle touchdown
        object.hull = 500;
        let mut dynamics = HelicopterDynamics::default();
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0x80), 1, 0, true, |angle| table.sin(angle), |angle| table.cos(angle));
        assert_eq!(object.hull, 500, "inside the gear allowance there is no damage");
        assert_eq!(dynamics.gear_health, 10);
    }

    #[test]
    fn collisions_off_never_damages_hull_or_gear() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0xe57fc;
        object.vy = -0x40000; // fatal-class impact
        object.hull = 500;
        let mut dynamics = HelicopterDynamics::default();
        integrate_airframe(&mut object, &mut dynamics, &control_frame(0), 1, 0, false, |angle| table.sin(angle), |angle| table.cos(angle));
        assert_eq!(object.hull, 500, "collisions-off: no terrain damage");
        assert_eq!(dynamics.gear_health, 10);
        // but the positional response still holds - no sinking through terrain
        assert!(object.alt >= 0, "ground clamp still applies with collisions off");
    }

    /// Player contact path 004ac1b3: `call 004a82f1` writes SLOPE-derived
    /// pitch/roll probed through the bilinear sampler - not the entry
    /// attitude - and the live hull then takes the -0x2d82d80 nose-down
    /// trim before the attitude-sum slope gate.
    #[test]
    fn ground_contact_snap_writes_slope_attitude_plus_live_hull_trim() {
        let table = SinTable::new();
        let mut object = heli();
        object.alt = 0xe57fc; // contact plane for terrain 0, gear deployed
        object.pitch = 0x1111_1111; // distinctive entry attitude - must NOT survive
        object.roll = 0x0222_2222;
        object.yaw = 0x2abc_def0;
        let mut dynamics = HelicopterDynamics::default();
        // A nonzero entry yaw rate makes the §9.6 yaw integration move yaw
        // before the contact branch - the oracle then holds yaw frozen, so
        // the entry value must be restored.
        dynamics.yaw_rate = 0x10000;
        let mut rng_state = dynamics.rng;
        // Bilinear lane: linear in z so the rotated fore/aft probes read a
        // nonzero longitudinal slope well inside the ±0x355555 clamp.
        let sampler = |_x_coord: i32, z_coord: i32| z_coord >> 5;
        integrate_airframe_with_wind(
            &mut object,
            &mut dynamics,
            &control_frame(0x80),
            1,
            0,
            true,
            0,
            0,
            &mut rng_state,
            |angle| table.sin(angle),
            |angle| table.cos(angle),
            &sampler,
            CaseDTerrainContact::land(),
            None,
            &crate::vehicle::VehicleProfile::COMANCHE,
        );
        // The align call consumes the post-§9.6 yaw (entry yaw - yaw_rate);
        // the contact branch never writes yaw, so that integrated value
        // stands (004ab5xx ran before the latch blocks further attitude
        // work - restoring entry yaw here eats one decayed step).
        let post_yaw = 0x2abc_def0u32.wrapping_sub(0xf800);
        let (_alt, slope_pitch, slope_roll) =
            crate::flight::ground_contact_probe_state(0, 0, post_yaw, sampler);
        assert!(
            slope_pitch != 0,
            "probe must see a longitudinal slope on this heightfield"
        );
        assert_eq!(
            object.pitch,
            slope_pitch.wrapping_add(cg_mission::WING_SECONDARY_PITCH_TRIM as u32),
            "live hull: slope pitch plus the -0x2d82d80 trim"
        );
        assert_eq!(object.roll, slope_roll, "roll is the raw slope value");
        assert_ne!(object.pitch, 0x1111_1111, "entry attitude must not be restored");
        assert_ne!(object.roll, 0x0222_2222);
        assert_eq!(
            object.yaw, post_yaw,
            "oracle holds yaw frozen through contact - the touchdown tick's integrated yaw stands"
        );
        assert_eq!(object.alt, 0xe57fc, "the gear-offset floor overwrites the align mean");
        assert_eq!(dynamics.yaw_rate, 0x9e000);
        assert!(dynamics.ground_contact_prev);
    }

    /// Dead hull (DAT_0046cd80 <= 0): ebp is never reloaded from the slope
    /// result, so pitch receives `floor - 0x2d82d80` directly - the shipped
    /// floor-write quirk, not slope + trim.
    #[test]
    fn ground_contact_dead_hull_writes_floor_minus_trim_quirk() {
        let table = SinTable::new();
        let mut object = heli();
        object.hull = 0;
        object.alt = 0xe57fc;
        object.pitch = 0x1111_1111;
        object.roll = 0x0222_2222;
        let mut dynamics = HelicopterDynamics::default();
        let mut rng_state = dynamics.rng;
        let sampler = |_x_coord: i32, z_coord: i32| z_coord >> 5;
        integrate_airframe_with_wind(
            &mut object,
            &mut dynamics,
            &control_frame(0x80),
            1,
            0,
            true,
            0,
            0,
            &mut rng_state,
            |angle| table.sin(angle),
            |angle| table.cos(angle),
            &sampler,
            CaseDTerrainContact::land(),
            None,
            &crate::vehicle::VehicleProfile::COMANCHE,
        );
        assert_eq!(
            object.pitch,
            (0xe57fci32).wrapping_add(cg_mission::WING_SECONDARY_PITCH_TRIM) as u32,
            "dead hull: pitch is the floor value minus the trim, not the slope"
        );
        // roll still carries the slope-derived value from the align call.
        let (_alt, _pitch, slope_roll) =
            crate::flight::ground_contact_probe_state(0, 0, 0, sampler);
        assert_eq!(object.roll, slope_roll);
        assert_eq!(dynamics.yaw_rate, 0x9e000);
        assert!(dynamics.ground_contact_prev);
    }
}
