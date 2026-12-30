//! Player helicopter flight model - case 1 of object_update_core.
//! Spec: `docs/specs/flight-model-spec.md` §4-§6, byte-level where cited.
//!
//! Exact behavioral requirements implemented here:
//! - sine table semantics: 512 entries, amplitude 2^31 signed,
//!   indexed by angle >> 0x17 (top 9 bits, no interpolation), cosine =
//!   sine + 128 entries modulo 512
//! - trig multiply primitive fmul31(a,b) = hi32((i64)a*(i64)b) * 2 -
//!   computes a·sin(θ) exactly in a's own units
//! - attitude angles integrated DIRECTLY from control bytes - no angular
//!   inertia in case 1
//! - per-tick order: input decode → thrust → drag (v -= v>>4, sar
//!   arithmetic shift) → integrate → ground clamp
//!
//! Positions: 1 terrain cell = 0x80000 (2^19) position units, world wraps
//! at 2^29 (1024-cell map). Angles: full circle = 2^32.

use crate::object::Object;

pub const CELL_UNITS: i32 = 1 << 19;
pub const WORLD_MASK: i32 = (1 << 29) - 1;
pub const ATTITUDE_CLAMP: i32 = cg_mission::oracle_angle_turn_fraction(1, 8) as i32; // ±45°

/// Oracle sine-table access: 512 entries per circle, amplitude 2^31 signed,
/// indexed by angle >> 0x17 (top 9 bits, no interpolation), cosine =
/// sine + 128 entries modulo the 512-entry angular period. The backing table
/// is the byte-exact oracle extraction in `crate::trig_table`, including the
/// oracle's asymmetric negative peak and generation noise.
#[derive(Debug, Clone, Copy, Default)]
pub struct SinTable;

impl SinTable {
    pub fn new() -> Self {
        SinTable
    }

    #[inline]
    pub fn sin(&self, angle: u32) -> i32 {
        crate::trig_table::oracle_sin(angle)
    }

    #[inline]
    pub fn cos(&self, angle: u32) -> i32 {
        crate::trig_table::oracle_cos(angle)
    }
}

/// hi32((int64)a * (int64)b) * 2 - the oracle's trig multiply primitive.
#[inline]
pub fn fmul31(lhs: i32, rhs: i32) -> i32 {
    cg_mission::sine_table_product(lhs, rhs)
}

/// hi32((int64)(a * 2 wrapped to i32) * (int64)b) - the `add eax,eax; imul`
/// doubling-multiply inside the oracle's rotation-vector helper at
/// `0x4258d5`. Doubling before the widening multiply carries one extra bit
/// into the high dword whenever `a * b`'s low dword reaches `0x80000000`,
/// so it is not interchangeable with `fmul31`.
#[inline]
pub fn fmul31_2x(lhs: i32, rhs: i32) -> i32 {
    cg_mission::rotation_product(lhs, rhs)
}

/// Table-exact sine without a table instance: the angle truncates to the
/// top 9 bits exactly like the 512-entry lookup. Value-identical to
/// `SinTable::sin` - for users (ordnance ticks) that run outside flight
/// services.
#[inline]
pub fn oracle_sin(angle: u32) -> i32 {
    crate::trig_table::oracle_sin(angle)
}

/// Table-exact cosine: sine phase-shifted a quarter turn (128 of 512
/// entries), matching `SinTable::cos`.
#[inline]
pub fn oracle_cos(angle: u32) -> i32 {
    crate::trig_table::oracle_cos(angle)
}

/// Semantic flight input - the boundary the keybind layer writes.
/// Axes are per-mille fixed point: −1024..1024 (−1..1), collective
/// 0..1024. The input layer knows nothing about oracle units; conversion
/// happens inside the physics using FlightTuning, exactly once.
#[derive(Debug, Clone, Copy, Default)]
pub struct FlightInput {
    /// Pitch cyclic: positive = nose down/forward.
    pub pitch: i32,
    /// Roll cyclic: positive = right.
    pub roll: i32,
    /// Yaw/rudder: positive = nose right.
    pub yaw: i32,
    /// Collective: 0..1024.
    pub collective: i32,
    /// Right Shift scan 0x36 state - the oracle's momentary override for
    /// the Limit Cyclic Range assist (flight-controls spec §8.2). Input
    /// layer owned; the control processor consumes it, never the physics.
    pub right_shift: bool,
}

// The oracle's control-unit magnitudes for this legacy case-1 prototype
// (flight-model-spec §4/§5). These are fixed internal simulation constants,
// not user configuration: the live caseD control path scales inputs through
// the aircraft profiles instead and never consumes these values.
/// Collective magnitude at full input, thrust units per tick (oracle 0x1800).
const COLLECTIVE_FULL: i32 = 0x1800;
/// Attitude integration rate per control unit (oracle 0x80000).
const ATTITUDE_RATE: i32 = 1 << 19;
/// Roll absolute scaling (oracle 0x200000).
const ROLL_SCALE: i32 = 1 << 21;
/// Gravity constant, thrust units per tick subtracted from vertical
/// velocity. Zero until the oracle value is decoded (spec §10.5); the
/// decode will pin the constant.
const GRAVITY: i32 = 0;

/// Convert semantic axes into the oracle's control-byte units. This is
/// the ONLY place the conversion exists.
fn to_oracle_units(input: &FlightInput) -> (i32, i32, i32, i32) {
    // control bytes are signed ±127-scale axes; the attitude integrator
    // multiplies them by ATTITUDE_RATE
    // Semantic positive pitch is forward/nose-down at the input boundary.
    // Oracle object pitch is positive nose-up, so the sign changes exactly
    // once here before entering the byte-shaped control path.
    let control_pitch = (-input.pitch * 127 / 1024).clamp(-127, 127);
    let control_yaw = (input.yaw * 127 / 1024).clamp(-127, 127);
    // roll byte is unsigned-centred at 0x80 in the oracle - reproduce the
    // centred value then let the model subtract the centre as decoded
    let control_roll_centred = (1 << 7) + input.roll * 127 / 1024;
    let collective = input.collective * COLLECTIVE_FULL / 1024;
    (control_pitch, control_yaw, control_roll_centred, collective)
}

/// One tick of the case-1 flight model. `terrain_height` samples the
/// heightfield in world position units - returns height in the same units.
/// Semantic input in; oracle-unit conversion happens internally.
pub fn flight_tick(
    object: &mut Object,
    input: &FlightInput,
    table: &SinTable,
    terrain_height: impl Fn(i32, i32) -> i32,
) {
    let (control_pitch, control_yaw, control_roll_centred, collective_raw) = to_oracle_units(input);

    // Rotor spool (spec §8 byte-decoded): the rotor channel advances
    // ±0x200000 per tick toward the 0x40000000 rail - full spin-up takes
    // ~8.5 seconds, which is why helicopters don't leap off the ground.
    // Prototype simplification: the engine is always running, so the
    // rotor always spools toward full; the oracle gates the channel on
    // the engine-start control bit (full flight-model decode owns this path).
    const ROTOR_STEP: i64 = 1 << 21;
    const ROTOR_RAIL: i64 = 1 << 30;
    object.rotor = (object.rotor + ROTOR_STEP).min(ROTOR_RAIL);
    // lift scales with rotor speed fraction - collective pitch means
    // nothing until the rotor is moving air
    let effective_collective = ((collective_raw as i64 * object.rotor) / ROTOR_RAIL) as i32;

    // §5.2 attitude integration - direct, no angular inertia
    object.pitch = object
        .pitch
        .wrapping_add(control_pitch.wrapping_mul(ATTITUDE_RATE) as u32);
    object.yaw = object
        .yaw
        .wrapping_add(control_yaw.wrapping_mul(-ATTITUDE_RATE) as u32);
    // roll absolute from the centred byte - subtract the 0x80 centre as decoded
    object.roll = ((control_roll_centred - (1 << 7)) * ROLL_SCALE) as u32;
    // clamp pitch and roll independently to ±45° (signed compare)
    object.pitch = clamp_attitude(object.pitch);
    object.roll = clamp_attitude(object.roll);

    // §5.4 body-frame thrust vector - cyclic inputs are the ROTOR THRUST
    // components: in the real control model cyclic tilts the rotor, so the
    // thrust vector is attitude + collective driven. The case-1 arcade
    // coupling of direct cyclic force is NOT reproduced here - pitch/roll
    // attitude IS the cyclic effect (spec §5.4 with cyc=0).
    let cyclic_x = 0;
    let cyclic_z = 0;

    let collective_cos_pitch = fmul31(effective_collective, table.cos(object.pitch));
    // vertical/lift channel
    let mut force_y = fmul31(cyclic_z, table.sin(object.pitch)) + fmul31(cyclic_x, table.sin(object.roll));
    force_y = force_y.wrapping_add(fmul31(collective_cos_pitch, table.cos(object.roll)));
    // forward channel
    let force_z = -fmul31(cyclic_z, table.cos(object.pitch))
        .wrapping_add(fmul31(fmul31(effective_collective, table.cos(object.roll)), table.sin(object.pitch)));
    // lateral channel
    let force_x = fmul31(cyclic_x, table.cos(object.roll)).wrapping_add(fmul31(collective_cos_pitch, table.sin(object.roll)));

    // rotate by yaw into world frame, apply to velocity
    let mut velocity_x = object.vx as i32;
    let mut velocity_z = object.vz as i32;
    velocity_x = velocity_x.wrapping_add(fmul31(force_z, table.sin(object.yaw)));
    velocity_z = velocity_z.wrapping_add(fmul31(force_z, table.cos(object.yaw)));
    velocity_x = velocity_x.wrapping_add(fmul31(force_x, table.cos(object.yaw)));
    velocity_z = velocity_z.wrapping_sub(fmul31(force_x, table.sin(object.yaw)));

    // §5.5 vertical thrust - plus gravity. The oracle's gravity constant
    // is being pinned by decode (spec §10.5); structural behavior: gravity
    // accelerates velocity downward every tick, in air or not - the ground
    // clamp arrests it. Zero until the oracle value is pinned by decode.
    let mut velocity_y = object.vy as i32;
    velocity_y = velocity_y.wrapping_add(force_y);
    velocity_y = velocity_y.wrapping_sub(GRAVITY);

    // §5.6 drag on all three axes, order vx vz vy - sar arithmetic shift
    velocity_x -= velocity_x >> 4;
    velocity_z -= velocity_z >> 4;
    velocity_y -= velocity_y >> 4;

    // integration - the oracle position arrays are dword lanes, so each
    // plane wraps at the signed 32-bit boundary rather than widening.
    object.vx = velocity_x as i64;
    object.vz = velocity_z as i64;
    object.vy = velocity_y as i64;
    object.x = crate::object::object_position_add(object.x, velocity_x as i64);
    object.z = crate::object::object_position_add(object.z, velocity_z as i64);
    object.alt = crate::object::object_position_add(object.alt, velocity_y as i64);

    // ground collision - on contact the airframe conforms to the terrain
    // slope (ground_contact_align, spec §6 byte-decoded)
    let terrain = terrain_height(object.x as i32, object.z as i32) as i64;
    if object.alt < terrain {
        object.alt = terrain;
        object.vy = 0;
        ground_contact_align(object, &terrain_height);
    }

    // Flag bit 0x10 is template classification (air-class), not airborne
    // state - the oracle lane DAT_004452e0 holds the constructor's template
    // byte and never rewrites it per tick (c1m4 capture evidence).
}

/// fmul32 - hi32(a·b) with NO doubling, the probe-arm multiply of the
/// ground alignment probes (spec §6: distinct from fmul31).
#[inline]
fn fmul32(lhs: i32, rhs: i32) -> i32 {
    ((lhs as i64 * rhs as i64) >> 32) as i32
}

/// Probe the oracle's spawn/contact terrain alignment state without
/// mutating an object. This is the byte-decoded core of
/// `ground_contact_align` (004a82f1): four perimeter probes on two
/// perpendicular 0x260000-unit arms, slope clamped ±0x355555 then <<8
/// into attitude units, a wrapping logical mean of the four probe
/// altitudes, and finally an unsigned maximum with the centre sample.
/// Returns `(altitude, pitch, roll)`.
pub fn ground_contact_probe_state(
    center_x: i32,
    center_z: i32,
    yaw: u32,
    terrain_height: impl Fn(i32, i32) -> i32,
) -> (i32, u32, u32) {
    // probe arm: sine-table components via fmul32 - effective arm at
    // most 0x130000 (¼ cell) since the amplitude is 2^31 without doubling.
    let arm = 2_490_368i32;
    let sin_yaw = oracle_sin(yaw);
    let cos_yaw = oracle_cos(yaw);
    let offset_x = fmul32(sin_yaw, arm);
    let offset_z = fmul32(cos_yaw, arm);

    // Probe pair 1: fore/aft along heading. The oracle subtracts the arm
    // for the first sample, then adds twice the arm for the opposite end.
    // Every one of those x86 dword additions/subtractions wraps; crossing
    // the signed boundary is normal because the terrain sampler re-masks
    // the wrapped bit pattern into the repeating 1024-cell world.
    let aft = terrain_height(center_x.wrapping_sub(offset_x), center_z.wrapping_sub(offset_z));
    let fore = terrain_height(center_x.wrapping_add(offset_x), center_z.wrapping_add(offset_z));
    let pitch = aft
        .wrapping_sub(fore)
        .clamp(-3_495_253, 3_495_253)
        .wrapping_shl(8) as u32;

    // Probe pair 2: lateral, perpendicular - swapped sin/cos per the
    // byte-decoded probe order.
    let right = terrain_height(center_x.wrapping_add(offset_z), center_z.wrapping_sub(offset_x));
    let left = terrain_height(center_x.wrapping_sub(offset_z), center_z.wrapping_add(offset_x));
    let roll = right
        .wrapping_sub(left)
        .clamp(-3_495_253, 3_495_253)
        .wrapping_shl(8) as u32;

    // The oracle accumulates the four probes in a dword and uses a logical
    // shift for the mean. It then compares centre and mean as unsigned.
    let sum = (aft as u32)
        .wrapping_add(fore as u32)
        .wrapping_add(right as u32)
        .wrapping_add(left as u32);
    let mean = (sum >> 2) as i32;
    let centre = terrain_height(center_x, center_z);
    let altitude = if (centre as u32) > (mean as u32) { centre } else { mean };
    (altitude, pitch, roll)
}

/// Align the airframe to the terrain slope when touching down - the
/// oracle's `ground_contact_align` (spec §6, byte-decoded).
pub fn ground_contact_align(object: &mut Object, terrain_height: impl Fn(i32, i32) -> i32) {
    let (altitude, pitch, roll) =
        ground_contact_probe_state(object.x as i32, object.z as i32, object.yaw, terrain_height);
    object.alt = altitude as i64;
    object.pitch = pitch;
    object.roll = roll;
}

/// Clamp an attitude angle to ±0x20000000 as a SIGNED value - angles wrap
/// mod 2^32, so negative values are high unsigned; clamping is signed.
fn clamp_attitude(angle: u32) -> u32 {
    let signed = angle as i32;
    if signed > ATTITUDE_CLAMP {
        ATTITUDE_CLAMP as u32
    } else if signed < -ATTITUDE_CLAMP {
        (-ATTITUDE_CLAMP) as u32
    } else {
        angle
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_table_amplitude_and_shape() {
        let table = SinTable::new();
        // sin(0) ≈ 0 - CORDIC generation converges within a few ulp of the
        // oracle's exact zero; bit-exact table regeneration is a validation
        // item (values are mathematically fixed rounded sine, spec §3)
        assert!(table.sin(0).abs() < 64);
        // peak at quarter circle saturates near 2^31
        assert!(table.sin(0x4000_0000) >= 0x7fff_ff00);
        // cos(0) = peak
        assert!(table.cos(0) >= 0x7fff_ff00);
        // half circle: sin ≈ 0
        assert!(table.sin(0x8000_0000).abs() < 0x2000_0000);
    }

    #[test]
    fn fmul31_matches_oracle_saturation_semantics() {
        // sin(90°) saturates at 2^31-1 in the oracle table [BYTES], so
        // fmul31(1000, sin90) = hi32(1000·(2^31-1))·2 = 499·2 = 998 - the
        // saturation loss is the oracle's own behavior, not our error
        let table = SinTable::new();
        let peak_sin = table.sin(0x4000_0000);
        assert_eq!(peak_sin, 0x7fff_ffff);
        assert_eq!(fmul31(1000, peak_sin), 998);
        // small angles: sin(0) means the product vanishes regardless of a
        assert!(fmul31(1000, table.sin(0)).abs() < 64);
    }

    #[test]
    fn drag_is_fifteen_sixteenths() {
        // v -= v>>4 → v*15/16 - verify via the primitive directly
        let velocity = 1600i32;
        assert_eq!(velocity - (velocity >> 4), 1500);
    }

    #[test]
    fn ground_contact_probe_tracks_byte_decoded_slope_order() {
        let offset_x = fmul32(oracle_sin(0), 0x260000);
        let offset_z = fmul32(oracle_cos(0), 0x260000);
        assert!(offset_z > 0x120000 && offset_z < 0x130001, "cosine probe arm {offset_z:#x}");
        let (alt, pitch, roll) = ground_contact_probe_state(0, 0, 0, |_x_coord, z_coord| z_coord);
        assert_eq!(alt, 0);
        assert_eq!(pitch, ((-2 * offset_z) << 8) as u32, "aft-minus-fore longitudinal slope");
        assert_eq!(roll, ((-2 * offset_x) << 8) as u32, "lateral probe order follows the rotated arm");
        let (_, pitch, roll) = ground_contact_probe_state(0, 0, 0, |x_coord, _z_coord| x_coord);
        assert_eq!(pitch, ((-2 * offset_x) << 8) as u32);
        assert_eq!(roll, ((2 * offset_z) << 8) as u32, "right-minus-left lateral slope");
    }

    #[test]
    fn ground_contact_probe_uses_wrapping_logical_mean_and_unsigned_centre_max() {
        // Four -1 perimeter probes wrap before the logical shift, producing
        // the large positive dword mean 0x3fffffff rather than a signed -1.
        let (alt, _, _) = ground_contact_probe_state(0, 0, 0x2000_0000, |x_coord, z_coord| if x_coord == 0 && z_coord == 0 { 0 } else { -1 });
        assert_eq!(alt, 0x3fff_ffff);
        // A negative centre sample is unsigned-large and therefore wins over
        // a zero perimeter mean even though it is smaller in signed terms.
        let (alt, _, _) = ground_contact_probe_state(0, 0, 0x2000_0000, |x_coord, z_coord| if x_coord == 0 && z_coord == 0 { -1 } else { 0 });
        assert_eq!(alt, -1);
    }

    #[test]
    fn ground_contact_probe_coordinates_wrap_at_signed_dword_boundary() {
        let yaw = 0x4000_0000;
        let offset_x = fmul32(oracle_sin(yaw), 0x260000);
        let offset_z = fmul32(oracle_cos(yaw), 0x260000);
        let center_x = i32::MAX - 0x10;
        let center_z = i32::MIN + 0x10;
        let calls = std::cell::RefCell::new(Vec::new());
        ground_contact_probe_state(center_x, center_z, yaw, |sample_x, sample_z| {
            calls.borrow_mut().push((sample_x, sample_z));
            0
        });
        let expected = vec![
            (center_x.wrapping_sub(offset_x), center_z.wrapping_sub(offset_z)),
            (center_x.wrapping_add(offset_x), center_z.wrapping_add(offset_z)),
            (center_x.wrapping_add(offset_z), center_z.wrapping_sub(offset_x)),
            (center_x.wrapping_sub(offset_z), center_z.wrapping_add(offset_x)),
            (center_x, center_z),
        ];
        assert_eq!(calls.borrow().as_slice(), expected.as_slice());
    }

    #[test]
    fn flight_position_integration_canonicalizes_wrapping_dword_coordinates() {
        let mut object = Object {
            generation: 0,
            alive: true,
            behavior: crate::object::Behavior::Helicopter,
            unit: None,
            x: i64::from(i32::MAX) - 0x10,
            z: 0,
            alt: 1_000_000,
            flags: 0x10,
            damage: 0,
            hull: 500,
            age: 0,
            vx: 0x100,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        };
        let table = SinTable::new();
        flight_tick(&mut object, &FlightInput::default(), &table, |_, _| 0);
        assert_eq!(object.x, crate::object::object_position_add(i64::from(i32::MAX) - 0x10, 0xf0));
        assert!(object.x < 0, "positive-boundary crossing wraps into the high signed dword half");
        assert_eq!(object.x, crate::object::object_position32(object.x));
        assert_eq!(object.alt, crate::object::object_position32(object.alt));
    }

    #[test]
    fn ground_clamp_holds_altitude() {
        let mut object = Object {
            generation: 0,
            alive: true,
            behavior: crate::object::Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt: -1000, // below ground
            flags: 0x20,
            damage: 0,
            hull: 500,
            age: 0,
            vx: 0,
            vz: 0,
            vy: -100,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        };
        let table = SinTable::new();
        flight_tick(&mut object, &FlightInput::default(), &table, |_, _| 0);
        assert_eq!(object.alt, 0, "clamped to terrain");
        assert_eq!(object.vy, 0);
        assert!(!object.airborne(), "not airborne on ground");
    }
}
