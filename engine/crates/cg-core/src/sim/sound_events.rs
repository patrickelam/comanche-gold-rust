//! Simulation-emitted sound and landing cue value types.
//!
//! These types are deterministic simulation output. They contain no playback
//! logic; the host owns audio devices, sample lookup, mixing, and voice
//! allocation.

use crate::object::ObjectId;

/// Oracle player landing-support cue state. `horizontal_distance` is the
/// scan distance and `effective_radius` the scaled support radius used by the
/// HUD cue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LandingCue {
    pub horizontal_distance: u32,
    pub effective_radius: u32,
}

/// Persistent positional object-loop binding stored in the oracle's
/// per-object sound arrays (`DAT_00466580`/`DAT_00466d80`/`DAT_00467580`).
/// The presentation host scans these bindings; they do not feed back into
/// simulation behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectSoundLoop {
    pub sound_number: u8,
    pub range_class: u8,
    pub base_pitch: u32,
}

/// Byte-decoded constructor binding shared by rockets and guided missiles:
/// sound 0x12 (`MISSILE.WAV`), range class 4, normal 16.16 pitch.
pub const MISSILE_OBJECT_SOUND_LOOP: ObjectSoundLoop = ObjectSoundLoop {
    sound_number: 18,
    range_class: 4,
    base_pitch: 1 << 16,
};

/// Packed positional one-shot identity used by the oracle direct-fire
/// constructors (`AH` sound number, `AL` range class).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionalSoundSpec {
    pub sound_number: u8,
    pub range_class: u8,
}

/// GUN1/GUN4-family tracer fire and HELO/CHIN weapon mode 0: AX=0x0702.
pub const GUN1_DIRECT_FIRE_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 7,
    range_class: 2,
};
/// GUN2-family heavy direct fire: AX=0x0a01.
pub const GUN2_DIRECT_FIRE_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 10,
    range_class: 1,
};
/// WING fixed-wing weapon mode 0: AX=0x0c02. The single-player class-0
/// cannon path deliberately has no corresponding byte-evident spawn-time
/// report; multiplayer adds a documented positional player-cannon report so
/// remote peers can hear one another.
pub const WING_DIRECT_FIRE_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 12,
    range_class: 2,
};
/// WING auxiliary/stores rail animation start: the WING tick reports
/// AX=0x0905 through positional helper 0040db7e on the rising edge of
/// packed-control byte 6 bit 0x04 (0045cab0..0045cabd).
pub const WING_AUX_RAIL_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 9,
    range_class: 5,
};
/// Landing-gear rail animation start shared by the HELO and WING NPC ticks:
/// AX=0x0805 through 0040db7e on the rising edge of packed-control byte 6
/// bit 0x01 (HELO 00459b8a..00459b8e, WING 0045cb6d..0045cb71). The WING
/// copy additionally requires the oracle ground-contact byte
/// `DAT_004a2d80[obj]` to be zero.
pub const NPC_GEAR_RAIL_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 8,
    range_class: 5,
};
/// Surviving-aircraft hit feedback: damage routine `004aaa49` invokes the
/// positional helper `0040db62` with packed AX=0x1102 - sound 0x11
/// (`hitbymis.wav`), range class 2 - before its own master-RNG draw. The
/// helper consumes one pitch draw at entry.
pub const AIRCRAFT_HIT_FEEDBACK_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 17,
    range_class: 2,
};
/// Artillery inbound whistle played at round spawn by oracle child
/// constructor 004acc1c when the low bit of its master-RNG draw is clear:
/// AX=0x1302, sound 0x13 (`ARTIL.WAV`), range class 2.
pub const ARTILLERY_WHISTLE_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 19,
    range_class: 2,
};
/// Land explosion report played by the common land/water explosion entry
/// 004a863a: AX=0x0600, sound 6 (`EXPLODE.WAV`), range class 0.
pub const LAND_EXPLOSION_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 6,
    range_class: 0,
};
/// Water explosion report played by the common land/water explosion entry
/// 004a863a when the terrain character byte is 0xf0 or above: AX=0x0402,
/// sound 4 (`WATEREXP.WAV`), range class 2.
pub const WATER_EXPLOSION_SOUND: PositionalSoundSpec = PositionalSoundSpec {
    sound_number: 4,
    range_class: 2,
};

/// One positional one-shot emitted by weapon construction. Positions use the
/// same raw object-position units as the object arena. `source` is the
/// authoritative object responsible for the report when the sim knows it;
/// legacy oracle constructor reports do not otherwise depend on the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionalSoundEvent {
    pub spec: PositionalSoundSpec,
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub source: Option<ObjectId>,
}

/// Non-positional direct mixer-voice reports emitted by object/weapon
/// constructors. These are presentation output like positional sound events;
/// the host owns sample lookup, voice allocation, queueing, and playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectVoiceEvent {
    /// Oracle artillery constructor 004ac9f8: direct sound 0x14, embedded
    /// silent gap at rate 0x180, then sound 0x15 on the same mixer voice.
    ArtilleryLaunchReport,
    /// Class-5 team-handoff acceptance: direct sound 0x26 (`wing061.wav`)
    /// with the oracle mixer control packed as 0xc000.
    WingmanHandoffAcknowledge,
}
