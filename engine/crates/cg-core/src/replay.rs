//! Packed oracle mission-recording frames and `.REC` container parsing.
//!
//! Recording frames are not keyboard or joystick input. They are the oracle
//! input mapper's post-assist packed control bytes consumed by the shared
//! helicopter physics core. Replay must therefore inject them below
//! `process_controls`, never translate them back through semantic axes.

const NEUTRAL_COLLECTIVE_BYTE: i32 = 128;
const NEUTRAL_COLLECTIVE_INTERNAL: i32 = 512;
const QUANTA_MASK: u8 = 15;
const WAYPOINT_COUNT_MASK: u8 = 224;
const WAYPOINT_COUNT_STEP: u8 = 32;
const MAP_ZOOM_IN_BIT: u8 = 1 << 1;
const MAP_ZOOM_OUT_BIT: u8 = 1 << 2;
const MAP_MODE_MASK: u8 = 24;
const GEAR_PULSE_BIT: u8 = 1;
const ROTOR_PULSE_BIT: u8 = 1 << 1;
const STORES_PULSE_BIT: u8 = 1 << 2;
const ACTUATOR_PULSE_MASK: u8 = GEAR_PULSE_BIT | ROTOR_PULSE_BIT | STORES_PULSE_BIT;
const CTRL_HELD_BIT: u8 = 1 << 3;
const ALTITUDE_LOCK_BIT: u8 = 1 << 4;
const VERTICAL_STABILIZER_BIT: u8 = 1 << 5;
const HOVER_HOLD_BIT: u8 = 1 << 6;
const TRIGGER_HELD_BIT: u8 = 1 << 7;
const WEAPON_CLASS_MASK: u8 = 7;
const TARGET_BREAK_BIT: u8 = 1 << 4;
const TARGET_MEMORY_SCAN_BIT: u8 = 1 << 5;
const TARGET_MEMORY_MODE_BIT: u8 = 1 << 6;
const TARGET_PRIORITY_MODE_BIT: u8 = 1 << 7;
const TARGETING_ONE_SHOT_MASK: u8 = TARGET_BREAK_BIT | TARGET_MEMORY_SCAN_BIT;
const TARGETING_MODE_RESTORE_MASK: u8 = TARGET_MEMORY_MODE_BIT | TARGET_PRIORITY_MODE_BIT;
const CONTROL_FEATURE_RESTORE_MASK: u8 = ALTITUDE_LOCK_BIT | VERTICAL_STABILIZER_BIT | HOVER_HOLD_BIT;
const END_MISSION_DRAW_BIAS: i8 = 16;
const END_MISSION_HIGH_BYTE: u8 = 204;
const MAX_CAMERA_MODE: u8 = 23;

/// One packed oracle control frame - the eight bytes copied by the lockstep
/// input copier. Byte meanings are documented in flight-controls-spec.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OracleControlFrame {
    pub bytes: [u8; 8],
}

impl OracleControlFrame {
    /// Packed command 5: start the 900-tick caseD signature-suppression
    /// countdown (DAT_004aa2d0), making the player detection radius zero.
    pub const COMMAND_SIGNATURE_SUPPRESSION: u8 = 5;
    pub const COMMAND_WINGMAN_ORDER: u8 = 12;
    pub const COMMAND_EXTERNAL_ALTITUDE_TARGET: u8 = 13;
    pub const COMMAND_PLAYBACK_DEBRIEF: u8 = 14;
    pub const COMMAND_END_MISSION: u8 = 15;
    /// Multiplayer-only respawn request carried on a dead lane's packed
    /// record under the `manual_respawn` death policy. Not an oracle
    /// command - lockstep peers read it after the barrier and re-seat the
    /// lane through `Sim::mp_respawn_player`.
    pub const COMMAND_RESPAWN_REQUEST: u8 = 4;

    pub fn new(bytes: [u8; 8]) -> Self {
        Self { bytes }
    }

    /// Byte 5 odd marks a special command frame rather than a normal flight
    /// control frame.
    pub fn is_command(&self) -> bool {
        self.bytes[5] & 1 != 0
    }

    pub fn command_tag(&self) -> Option<u8> {
        self.is_command().then(|| self.bytes[5] >> 1)
    }

    /// First control dword, little endian. This is the semantic parameter
    /// for parameter-bearing commands such as 0x0c/0x0d; for mapper tags
    /// 0x0e/0x0f it is the leftover packed flight-axis dword and has no
    /// parameter meaning.
    pub fn command_parameter(&self) -> u32 {
        u32::from_le_bytes([self.bytes[0], self.bytes[1], self.bytes[2], self.bytes[3]])
    }

    pub fn special_command(&self) -> Option<OracleSpecialCommand> {
        self.command_tag().map(|tag| OracleSpecialCommand { tag, parameter: self.command_parameter() })
    }

    /// Direct physics control frame. The first three axes are signed bytes;
    /// collective is unsigned. Bytes 6/7 are already oracle flag bytes. This
    /// conversion is meaningful only for even byte-5 flight frames.
    pub fn control_frame(&self) -> crate::helicopter_dynamics::ControlFrame {
        crate::helicopter_dynamics::ControlFrame {
            roll_cyclic: self.bytes[0] as i8 as i32,
            pitch_cyclic: self.bytes[1] as i8 as i32,
            pedal: self.bytes[2] as i8 as i32,
            collective: i32::from(self.bytes[3]),
            control_flags: i32::from(self.bytes[6]),
            response_flags: i32::from(self.bytes[7]),
        }
    }

    /// Physics frame safe for replay dispatch. In a special-command packet
    /// bytes 0..3 are the little-endian parameter, never cyclic/collective
    /// input; the physics frame uses neutral axes while preserving the valid
    /// byte-6/byte-7 flags in the second control dword.
    pub fn physics_control_frame(&self) -> crate::helicopter_dynamics::ControlFrame {
        let mut frame = self.control_frame();
        if self.is_command() {
            frame.roll_cyclic = 0;
            frame.pitch_cyclic = 0;
            frame.pedal = 0;
            frame.collective = NEUTRAL_COLLECTIVE_BYTE;
        }
        frame
    }

    pub fn fire_quanta(&self) -> u32 {
        u32::from(self.bytes[4] & QUANTA_MASK)
    }

    pub fn target_scan_quanta(&self) -> u32 {
        u32::from(self.bytes[4] >> 4)
    }

    /// Raw waypoint-cycle count bits in byte 5. These bits are not present in
    /// odd special-command frames.
    pub fn waypoint_cycle_bits(&self) -> u8 {
        self.bytes[5] & WAYPOINT_COUNT_MASK
    }

    pub fn gear_pulse(&self) -> bool {
        self.bytes[6] & GEAR_PULSE_BIT != 0
    }

    pub fn rotor_pulse(&self) -> bool {
        self.bytes[6] & ROTOR_PULSE_BIT != 0
    }

    pub fn stores_pulse(&self) -> bool {
        self.bytes[6] & STORES_PULSE_BIT != 0
    }

    pub fn external_altitude_lock(&self) -> bool {
        self.bytes[6] & ALTITUDE_LOCK_BIT != 0
    }

    pub fn vertical_stabilizer(&self) -> bool {
        self.bytes[6] & VERTICAL_STABILIZER_BIT != 0
    }

    pub fn hover_hold(&self) -> bool {
        self.bytes[6] & HOVER_HOLD_BIT != 0
    }

    pub fn trigger_held(&self) -> bool {
        self.bytes[6] & TRIGGER_HELD_BIT != 0
    }

    pub fn weapon_class(&self) -> usize {
        usize::from(self.bytes[7] & WEAPON_CLASS_MASK)
    }

    pub fn target_break(&self) -> bool {
        self.bytes[7] & TARGET_BREAK_BIT != 0
    }

    pub fn target_memory_scan(&self) -> bool {
        self.bytes[7] & TARGET_MEMORY_SCAN_BIT != 0
    }

    pub fn target_memory_mode(&self) -> bool {
        self.bytes[7] & TARGET_MEMORY_MODE_BIT != 0
    }

    pub fn target_priority_mode(&self) -> bool {
        self.bytes[7] & TARGET_PRIORITY_MODE_BIT != 0
    }

    /// Merge one generation's packed frame into the persistent control
    /// record with the lockstep copier semantics: bytes 0..3 copy verbatim,
    /// byte 5 keeps only its high waypoint-count bits and adds the frame's
    /// byte, byte 6 keeps only the low three latch bits and ORs the frame's
    /// byte, byte 7 copies verbatim. Byte 4 is untouched - the quanta byte
    /// is re-derived from the consumer accumulators.
    pub fn merge_control_frame(&mut self, frame: &OracleControlFrame) {
        self.bytes[..4].copy_from_slice(&frame.bytes[..4]);
        self.bytes[5] = (self.bytes[5] & WAYPOINT_COUNT_MASK).wrapping_add(frame.bytes[5]);
        self.bytes[6] = (self.bytes[6] & ACTUATOR_PULSE_MASK) | frame.bytes[6];
        self.bytes[7] = frame.bytes[7];
    }

    /// Write the quanta byte (`DAT_0046ed84`): high nibble queued target
    /// scans, low nibble fire quanta - the pair oracle consumers drain in
    /// place.
    pub fn set_quanta_byte(&mut self, fire_quanta: u8, target_scan_quanta: u8) {
        self.bytes[4] = ((target_scan_quanta & QUANTA_MASK) << 4) | (fire_quanta & QUANTA_MASK);
    }

    /// caseD/004a7ec0 waypoint-cycle drain: one `0x20` step off byte 5's
    /// waypoint-cycle count on the four-tick cadence. Callers gate on
    /// [`Self::waypoint_cycle_bits`] being nonzero.
    pub fn decrement_waypoint_cycle_bits(&mut self) {
        self.bytes[5] = self.bytes[5].wrapping_sub(WAYPOINT_COUNT_STEP);
    }

    /// End-mission command latch clear (`DAT_0046ed85 &= 0xe0`): byte 5
    /// keeps only the waypoint-cycle count bits.
    pub fn retain_waypoint_cycle_bits(&mut self) {
        self.bytes[5] &= WAYPOINT_COUNT_MASK;
    }

    /// Actuator pulse requests on byte 6 - one-tick start pulses the airframe
    /// rails consume.
    pub fn request_gear_pulse(&mut self) {
        self.bytes[6] |= GEAR_PULSE_BIT;
    }

    pub fn request_rotor_pulse(&mut self) {
        self.bytes[6] |= ROTOR_PULSE_BIT;
    }

    pub fn request_stores_pulse(&mut self) {
        self.bytes[6] |= STORES_PULSE_BIT;
    }

    pub fn clear_gear_pulse(&mut self) {
        self.bytes[6] &= !GEAR_PULSE_BIT;
    }

    pub fn clear_rotor_pulse(&mut self) {
        self.bytes[6] &= !ROTOR_PULSE_BIT;
    }

    pub fn clear_stores_pulse(&mut self) {
        self.bytes[6] &= !STORES_PULSE_BIT;
    }

    /// Mask already-delivered actuator pulses out of a latch snapshot: byte
    /// 6 low bits the consumers have seen do not re-arm their actuators.
    pub fn clear_delivered_pulses(&mut self, delivered: u8) {
        self.bytes[6] &= !(delivered & ACTUATOR_PULSE_MASK);
    }

    /// Consume this tick's latch one-shots: byte-6 bits `0x01`/`0x04` are
    /// actuator start pulses and byte-7 bits `0x10`/`0x20` are targeting
    /// one-shots. Returns the delivered pulse mask - the pre-clear byte-6
    /// low bits - for the caller's delivered-bit ledger. Bit `0x02` (rotor
    /// enable) is a held level, not a consumed pulse, and survives.
    pub fn consume_latch_one_shots(&mut self) -> u8 {
        let delivered = self.bytes[6] & ACTUATOR_PULSE_MASK;
        self.bytes[6] &= !(GEAR_PULSE_BIT | STORES_PULSE_BIT);
        self.bytes[7] &= !TARGETING_ONE_SHOT_MASK;
        delivered
    }

    /// Death-head status clear: bytes 4..8 (quanta, waypoint/command,
    /// actuator, response) zeroed while the axes dword persists.
    pub fn clear_status_bytes(&mut self) {
        self.bytes[4..8].fill(0);
    }

    /// Death-count draw write: bytes 0..4 become `value` little-endian.
    pub fn write_control_dword_le(&mut self, value: u32) {
        self.bytes[..4].copy_from_slice(&value.to_le_bytes());
    }

    /// End-of-mission draw write (oracle `LAB_004aabb4` arm): the first
    /// control dword is reseeded from one master-stream draw -
    /// `CONCAT22(0xcc00, CONCAT11(b1, b0))` little-endian with
    /// `b0 = (i8)draw >> 5` and `b1 = ((i16)draw >> 13) - 0x10` - and byte 4
    /// (the quanta byte) clears. Bytes 5..8 are untouched.
    pub fn write_end_mission_draw(&mut self, draw: i32) {
        self.bytes[0] = (((draw as u8) as i8) >> 5) as u8;
        self.bytes[1] = ((((draw as u16) as i16) >> 13) as i8).wrapping_sub(END_MISSION_DRAW_BIAS) as u8;
        self.bytes[2] = 0;
        self.bytes[3] = END_MISSION_HIGH_BYTE;
        self.bytes[4] = 0;
    }

    /// Write the four packed axis bytes (roll, pitch, pedal, collective)
    /// in one step - the AI decision producers' common full-frame emit.
    pub fn set_axes(&mut self, roll: u8, pitch: u8, pedal: u8, collective: u8) {
        self.bytes[0] = roll;
        self.bytes[1] = pitch;
        self.bytes[2] = pedal;
        self.bytes[3] = collective;
    }

    /// Decode the ground-vehicle reinterpretation of this control frame
    /// (player-ground-vehicles spec §3). Byte semantics under the ground
    /// platform: byte 0 steering (i8), byte 1 throttle (i8, positive
    /// forward), byte 2 turret yaw delta (i8), byte 3 turret pitch delta
    /// reinterpreted as a signed i8 - the single shared encoding selected
    /// for the open byte-3 question, so peers cannot diverge. Byte 6 bit
    /// 0x10 is the held brake level and bit 0x20 the turret-recenter
    /// command; both reuse helicopter actuator bits that carry no meaning
    /// for a ground platform. Axis bytes are scaled by 8 into the ±1016
    /// internal-axis magnitude the host integrator produces. Special-
    /// command frames carry no axes and decode to the neutral input.
    pub fn ground_control_input(&self) -> crate::vehicle::GroundControlInput {
        if self.is_command() {
            return crate::vehicle::GroundControlInput::default();
        }
        crate::vehicle::GroundControlInput {
            steering: i32::from(self.bytes[0] as i8) * 8,
            throttle: i32::from(self.bytes[1] as i8) * 8,
            turret_yaw: i32::from(self.bytes[2] as i8) * 8,
            turret_pitch: i32::from(self.bytes[3] as i8) * 8,
            brake: self.bytes[6] & GROUND_BRAKE_BIT != 0,
            recenter_turret: self.bytes[6] & GROUND_TURRET_RECENTER_BIT != 0,
        }
    }

    /// Encode one semantic ground-control sample into bytes 0..3 and the
    /// byte-6 brake/recenter bits - the exact inverse of
    /// [`Self::ground_control_input`], so host input production and the
    /// sim decoder cannot drift apart. Other byte-6 bits (trigger held
    /// among them) are preserved.
    pub fn set_ground_control_input(&mut self, input: crate::vehicle::GroundControlInput) {
        let pack = |value: i32| -> u8 { (value / 8).clamp(-128, 127) as i8 as u8 };
        self.bytes[0] = pack(input.steering);
        self.bytes[1] = pack(input.throttle);
        self.bytes[2] = pack(input.turret_yaw);
        self.bytes[3] = pack(input.turret_pitch);
        self.bytes[6] = (self.bytes[6] & !(GROUND_BRAKE_BIT | GROUND_TURRET_RECENTER_BIT))
            | if input.brake { GROUND_BRAKE_BIT } else { 0 }
            | if input.recenter_turret { GROUND_TURRET_RECENTER_BIT } else { 0 };
    }
}

/// Ground-platform byte-6 assignments: the brake level reuses the
/// helicopter altitude-lock bit and the turret-recenter command reuses
/// the vertical-stabilizer bit (player-ground-vehicles spec §3). Neither
/// bit has a consumer on the ground platform.
pub const GROUND_BRAKE_BIT: u8 = ALTITUDE_LOCK_BIT;
pub const GROUND_TURRET_RECENTER_BIT: u8 = VERTICAL_STABILIZER_BIT;

/// A packed special command. Tag semantics are oracle caseD/menu commands;
/// the parameter occupies bytes 0..3 of the same frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OracleSpecialCommand {
    pub tag: u8,
    pub parameter: u32,
}

/// Generation-level input used to build the oracle's packed control frame.
///
/// This is the input-mapper boundary (`FUN_004acde8`), not the physics
/// boundary: axes are still semantic per-mille values here and are converted
/// through the pilot-assist mapper exactly once. Event fields are counts or
/// one-shot commands accumulated since the previous input generation;
/// persistent fields describe the state visible at the generation boundary.
/// Stateful mapper nuances that are not represented in the independent input
/// layer (for example collective-delta clearing of altitude lock) remain the
/// host input mapper's responsibility and are supplied through these fields.
#[derive(Debug, Clone, Copy)]
pub struct OracleGenerationInput {
    pub flight: crate::flight::FlightInput,
    /// Space/numpad-5 press counts entering the low nibble of byte 4.
    pub fire_events: u8,
    /// Enter/CapsLock scan counts entering the high nibble of byte 4.
    pub target_scan_events: u8,
    /// Consumed W presses for this generation. The oracle consumes at most
    /// three per mapper pass and emits `count << 5` in byte 5.
    pub waypoint_events: u8,
    /// Period scan: byte 5 bit 0x02.
    pub map_zoom_in: bool,
    /// Comma scan: byte 5 bit 0x04.
    pub map_zoom_out: bool,
    /// Low map-mode field in byte 5 bits 0x18 (values 0x00/0x08/0x10).
    pub map_mode: u8,
    pub trigger_held: bool,
    /// Ctrl-held level, byte 6 bit 0x08.
    pub ctrl_held: bool,
    /// Byte 6 bit 0x10 altitude-lock/external-target state.
    pub altitude_lock: bool,
    pub gear_pulse: bool,
    pub rotor_pulse: bool,
    pub stores_pulse: bool,
    /// Absolute selected weapon class in byte 7 bits 0..2.
    pub weapon_class: u8,
    /// Backspace target-break one-shot, byte 7 bit 0x10.
    pub target_break: bool,
    /// Immediate memory-scan one-shot, byte 7 bit 0x20.
    pub target_memory_scan: bool,
    /// TM-HOLD memory mode level, byte 7 bit 0x40.
    pub target_memory_mode: bool,
    /// Priority-targeting mode level, byte 7 bit 0x80.
    pub target_priority_mode: bool,
    /// Pending special command packet. When present, byte 5 becomes
    /// `(tag << 1) | 1`; bytes 4/6/7 remain the normally assembled input
    /// bits, matching the mapper tail. The mapper overwrites bytes 0..3
    /// with `parameter` only for the two parameter-bearing mapper commands
    /// 0x0c (wingman order) and 0x0d (external altitude target); other tags
    /// retain the packed flight axes exactly as the oracle producer leaves
    /// them.
    pub special_command: Option<OracleSpecialCommand>,
}

impl Default for OracleGenerationInput {
    fn default() -> Self {
        Self {
            flight: crate::flight::FlightInput::default(),
            fire_events: 0,
            target_scan_events: 0,
            waypoint_events: 0,
            map_zoom_in: false,
            map_zoom_out: false,
            map_mode: 0,
            trigger_held: false,
            ctrl_held: false,
            altitude_lock: false,
            gear_pulse: false,
            rotor_pulse: false,
            stores_pulse: false,
            weapon_class: 0,
            target_break: false,
            target_memory_scan: false,
            target_memory_mode: false,
            target_priority_mode: false,
            special_command: None,
        }
    }
}

/// Build one post-assist oracle control frame for an input generation.
///
/// The axis conversion and assist pass are the same operations the player
/// flight path performs, but the result is packed before physics. Recordings
/// must store these bytes; storing semantic axes would lose the mapper state
/// and double-apply assists on playback.
pub fn pack_oracle_generation_control(
    input: &OracleGenerationInput,
    model: crate::config::FlightModel,
    assists: &crate::config::PilotAssists,
    stress: i32,
) -> OracleControlFrame {
    let collective = (input.flight.collective / 4).clamp(0, 255);
    let raw_input = crate::helicopter_dynamics::RawControlInput {
        roll_cyclic: crate::helicopter_dynamics::oracle_axis_control_byte(input.flight.roll),
        pitch_cyclic: crate::helicopter_dynamics::oracle_axis_control_byte(-input.flight.pitch),
        pedal: crate::helicopter_dynamics::oracle_axis_control_byte(input.flight.yaw),
        collective,
        right_shift_held: input.flight.right_shift,
    };
    let mapped_frame = crate::helicopter_dynamics::process_controls(raw_input, model, assists, stress);
    let mut bytes = [0u8; 8];
    bytes[0] = mapped_frame.roll_cyclic as i8 as u8;
    bytes[1] = mapped_frame.pitch_cyclic as i8 as u8;
    bytes[2] = mapped_frame.pedal as i8 as u8;
    bytes[3] = mapped_frame.collective as u8;
    if let Some(command) = input.special_command {
        // 004ad6ab..004ad6c7: only mapper commands 0x0c and 0x0d replace
        // the first control dword with a parameter. The other odd-byte-5
        // commands leave the already assembled axes/collective in place.
        if matches!(
            command.tag,
            OracleControlFrame::COMMAND_WINGMAN_ORDER | OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET
        ) {
            bytes[..4].copy_from_slice(&command.parameter.to_le_bytes());
        }
        bytes[5] = (command.tag << 1) | 1;
    } else {
        bytes[5] = input.waypoint_events.min(3) << 5
            | (input.map_mode & MAP_MODE_MASK)
            | if input.map_zoom_out { MAP_ZOOM_OUT_BIT } else { 0 }
            | if input.map_zoom_in { MAP_ZOOM_IN_BIT } else { 0 };
    }
    bytes[4] = ((input.target_scan_events & QUANTA_MASK) << 4) | (input.fire_events & QUANTA_MASK);
    bytes[6] = mapped_frame.control_flags as u8
        | if input.trigger_held { TRIGGER_HELD_BIT } else { 0 }
        | if input.ctrl_held { CTRL_HELD_BIT } else { 0 }
        | if input.altitude_lock { ALTITUDE_LOCK_BIT } else { 0 }
        | if input.gear_pulse { GEAR_PULSE_BIT } else { 0 }
        | if input.rotor_pulse { ROTOR_PULSE_BIT } else { 0 }
        | if input.stores_pulse { STORES_PULSE_BIT } else { 0 };
    bytes[7] = mapped_frame.response_flags as u8
        | (input.weapon_class & WEAPON_CLASS_MASK)
        | if input.target_break { TARGET_BREAK_BIT } else { 0 }
        | if input.target_memory_scan { TARGET_MEMORY_SCAN_BIT } else { 0 }
        | if input.target_memory_mode { TARGET_MEMORY_MODE_BIT } else { 0 }
        | if input.target_priority_mode { TARGET_PRIORITY_MODE_BIT } else { 0 };
    OracleControlFrame::new(bytes)
}

/// Pack one input generation for a ground-vehicle player
/// (player-ground-vehicles spec §3). Bytes 0..3 carry the ground axes
/// through [`OracleControlFrame::set_ground_control_input`]; bytes 4..7
/// keep their platform-neutral fire/scan/waypoint/map/command/weapon/
/// targeting meanings bit-identical to [`pack_oracle_generation_control`].
/// The helicopter pilot-assist mapper never runs on a ground platform, so
/// the mapper-produced control/response flag bits are zero; byte 6 instead
/// carries the ground brake level and turret-recenter command in the two
/// actuator bits the ground platform reuses.
pub fn pack_ground_generation_control(
    input: &OracleGenerationInput,
    ground: crate::vehicle::GroundControlInput,
) -> OracleControlFrame {
    let mut bytes = [0u8; 8];
    if let Some(command) = input.special_command {
        // Special-command packets are platform-neutral: bytes 0..3 become
        // the parameter for the two parameter commands, exactly like the
        // helicopter mapper, and the ground axes are absent by design.
        if matches!(
            command.tag,
            OracleControlFrame::COMMAND_WINGMAN_ORDER | OracleControlFrame::COMMAND_EXTERNAL_ALTITUDE_TARGET
        ) {
            bytes[..4].copy_from_slice(&command.parameter.to_le_bytes());
        }
        bytes[5] = (command.tag << 1) | 1;
    } else {
        bytes[5] = input.waypoint_events.min(3) << 5
            | (input.map_mode & MAP_MODE_MASK)
            | if input.map_zoom_out { MAP_ZOOM_OUT_BIT } else { 0 }
            | if input.map_zoom_in { MAP_ZOOM_IN_BIT } else { 0 };
    }
    bytes[4] = ((input.target_scan_events & QUANTA_MASK) << 4) | (input.fire_events & QUANTA_MASK);
    bytes[6] = if input.trigger_held { TRIGGER_HELD_BIT } else { 0 }
        | if input.ctrl_held { CTRL_HELD_BIT } else { 0 };
    bytes[7] = (input.weapon_class & WEAPON_CLASS_MASK)
        | if input.target_break { TARGET_BREAK_BIT } else { 0 }
        | if input.target_memory_scan { TARGET_MEMORY_SCAN_BIT } else { 0 }
        | if input.target_memory_mode { TARGET_MEMORY_MODE_BIT } else { 0 }
        | if input.target_priority_mode { TARGET_PRIORITY_MODE_BIT } else { 0 };
    let mut frame = OracleControlFrame::new(bytes);
    if input.special_command.is_none() {
        frame.set_ground_control_input(ground);
    }
    frame
}

/// One recording sample: packed controls plus the camera-mode byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecFrame {
    pub control: OracleControlFrame,
    pub camera: u8,
}

/// Parsed `.REC` stream. Capacity is oracle-fixed at 8280 input generations.
/// One generation covers twelve 60 Hz simulation ticks, so the capacity is
/// 27.6 minutes of nominal mission time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OracleRec {
    pub mission_token: [u8; 4],
    pub frames: Vec<RecFrame>,
}

impl OracleRec {
    pub const HEADER_LEN: usize = 8;
    pub const FRAME_LEN: usize = 9;
    pub const MAX_FRAMES: usize = 8280;

    pub fn new(mission_token: [u8; 4], frames: Vec<RecFrame>) -> Self {
        Self { mission_token, frames }
    }

    /// Serialize the oracle container byte-for-byte: `C3rm`, the four mission
    /// token bytes, then each generation as eight packed control bytes plus
    /// one camera byte. Recorder offsets exclude this eight-byte header.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut serialized = Vec::with_capacity(Self::HEADER_LEN + self.frames.len() * Self::FRAME_LEN);
        serialized.extend_from_slice(b"C3rm");
        serialized.extend_from_slice(&self.mission_token);
        for frame in &self.frames {
            serialized.extend_from_slice(&frame.control.bytes);
            serialized.push(frame.camera);
        }
        serialized
    }

    pub fn mission_stem(&self) -> String {
        String::from_utf8_lossy(&self.mission_token).to_ascii_uppercase()
    }

    pub fn parse(data: &[u8]) -> Result<Self, RecParseError> {
        if data.len() < Self::HEADER_LEN {
            return Err(RecParseError::TooShort);
        }
        if &data[..4] != b"C3rm" {
            return Err(RecParseError::BadMagic);
        }
        if (data.len() - Self::HEADER_LEN) % Self::FRAME_LEN != 0 {
            return Err(RecParseError::Misaligned);
        }
        let frame_count = (data.len() - Self::HEADER_LEN) / Self::FRAME_LEN;
        if frame_count > Self::MAX_FRAMES {
            return Err(RecParseError::TooManyFrames);
        }
        let mut frames = Vec::with_capacity(frame_count);
        for index in 0..frame_count {
            let offset = Self::HEADER_LEN + index * Self::FRAME_LEN;
            let mut control = [0u8; 8];
            control.copy_from_slice(&data[offset..offset + 8]);
            let camera = data[offset + 8];
            // Camera-range validation is playback-mode state, not container
            // structure: state 6 overwrites the byte before use, while state
            // 2 raises the oracle corruption error when the byte is consumed.
            frames.push(RecFrame { control: OracleControlFrame::new(control), camera });
        }
        let mut mission_token = [0u8; 4];
        mission_token.copy_from_slice(&data[4..8]);
        Ok(OracleRec { mission_token, frames })
    }
}

/// Oracle demo-recorder state byte (`DAT_004b7f80`). Bit 1 marks playback;
/// bit 3 within playback selects live-camera writeback. The numeric values
/// are part of the oracle mode contract, not arbitrary Rust discriminants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OracleDemoState {
    Inactive,
    Record,
    PlaybackRecordedCamera,
    PlaybackLiveCamera,
}

impl OracleDemoState {
    pub fn oracle_byte(self) -> u8 {
        match self {
            Self::Inactive => 0,
            Self::Record => 1,
            Self::PlaybackRecordedCamera => 2,
            Self::PlaybackLiveCamera => 6,
        }
    }

    pub fn is_recording(self) -> bool {
        self == Self::Record
    }

    pub fn is_playback(self) -> bool {
        matches!(self, Self::PlaybackRecordedCamera | Self::PlaybackLiveCamera)
    }
}

/// Camera behavior selected by the BAR0 recording tokens. `RecordedCamera`
/// is state 2 (RECL/RECP); `LiveCamera` is state 6 (REVP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoPlaybackMode {
    RecordedCamera,
    LiveCamera,
}

/// Errors when entering playback from an in-memory recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStartError {
    EmptyRecording,
    /// `demo_playback_validate` rejects an initial camera byte above 0x17.
    /// Twenty-four camera modes exist (F1..F12 plus the modified rows).
    BadInitialCamera { camera: u8 },
}

/// Result of appending one generation to the recording buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordWriteResult {
    Written { frame: usize, at_capacity: bool },
    Full,
    NotRecording,
}

/// Result of consuming one generation from the playback buffer. Consumption
/// is the input-ring read (`FUN_004acd26`), not application into the object
/// control array; use [`OracleReplayPump`] or the cadence helpers below for
/// the one-generation ring delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackConsumeResult {
    Frame { generation: usize, frame: RecFrame },
    EndOfRecording,
    NotPlayback,
    CorruptedCamera { generation: usize, camera: u8 },
}

/// Host state restored by takeover (`demo_record_toggle` 004b81aa). The
/// oracle ORs the masks into the live input-mode bytes and resets the
/// collective internal lever to neutral 0x200. It does not restore the
/// camera-mode byte; the menu-spec wording refers to the weapon/targeting
/// control bits, not a camera-byte writeback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakeoverRestore {
    /// True when takeover happened before generation zero was consumed. The
    /// oracle discards the old buffer entirely in that case.
    pub fresh_recording: bool,
    /// Number of recording generations retained before the cut.
    pub retained_frames: usize,
    /// Byte 7 low weapon class from the last consumed generation.
    pub weapon_class: u8,
    /// Byte 7 bits 0xc0 to OR into the host targeting-mode byte.
    pub targeting_mode_mask: u8,
    /// Byte 6 bits 0x70 to OR into the host control-feature byte.
    pub control_feature_mask: u8,
    /// Oracle neutral internal collective written at takeover.
    pub neutral_collective_internal: i32,
}

/// In-memory oracle demo buffer and mode machine. This type intentionally
/// performs no filesystem I/O: RECL/RECW host code owns `<mission>.REC`
/// naming and bytes, while this machine owns the oracle buffer semantics.
#[derive(Debug, Clone)]
pub struct OracleDemo {
    mission_token: [u8; 4],
    frames: Vec<RecFrame>,
    state: OracleDemoState,
    /// Next unconsumed generation. This is the byte-oriented oracle read
    /// offset divided by nine; like the oracle offset it excludes the header.
    read_frame: usize,
}

impl OracleDemo {
    /// `demo_record_start`: allocate the recording buffer, write `C3rm` and
    /// the mission token, and enter state 1. The fixed oracle allocation is
    /// represented logically; capacity enforcement uses `MAX_FRAMES`.
    pub fn new_recording(mission_token: [u8; 4]) -> Self {
        Self {
            mission_token,
            frames: Vec::new(),
            state: OracleDemoState::Record,
            read_frame: 0,
        }
    }

    /// RECL: the host loads `<mission>.REC` from disk, parses it, restarts
    /// the mission, then enters state-2 recorded-camera playback. The native
    /// loader enters state 2 even for an empty payload and does not perform
    /// RECP's initial-camera validation; malformed camera bytes are rejected
    /// when consumed. Raw-file structural validation remains `OracleRec::parse`.
    pub fn start_recl(recording: OracleRec) -> Self {
        Self {
            mission_token: recording.mission_token,
            frames: recording.frames,
            state: OracleDemoState::PlaybackRecordedCamera,
            read_frame: 0,
        }
    }

    /// RECP: restart and validate the existing in-memory recording in
    /// state-2 recorded-camera playback.
    pub fn start_recp(recording: OracleRec) -> Result<Self, PlaybackStartError> {
        Self::start_playback(recording, DemoPlaybackMode::RecordedCamera)
    }

    /// REVP: restart the existing in-memory recording in state-6 playback.
    /// The viewer's live camera byte is written into each consumed frame.
    pub fn start_revp(recording: OracleRec) -> Result<Self, PlaybackStartError> {
        Self::start_playback(recording, DemoPlaybackMode::LiveCamera)
    }

    /// Enter playback from an already populated in-memory recording. This is
    /// the common implementation behind RECP and REVP. Empty memory leaves
    /// the oracle state unchanged rather than entering playback, which the
    /// host-visible API reports as [`PlaybackStartError::EmptyRecording`].
    /// RECL uses the distinct loader semantics of [`OracleDemo::start_recl`].
    pub fn start_playback(recording: OracleRec, mode: DemoPlaybackMode) -> Result<Self, PlaybackStartError> {
        if recording.frames.is_empty() {
            return Err(PlaybackStartError::EmptyRecording);
        }
        if mode == DemoPlaybackMode::RecordedCamera && recording.frames[0].camera > MAX_CAMERA_MODE {
            return Err(PlaybackStartError::BadInitialCamera { camera: recording.frames[0].camera });
        }
        Ok(Self {
            mission_token: recording.mission_token,
            frames: recording.frames,
            state: match mode {
                DemoPlaybackMode::RecordedCamera => OracleDemoState::PlaybackRecordedCamera,
                DemoPlaybackMode::LiveCamera => OracleDemoState::PlaybackLiveCamera,
            },
            read_frame: 0,
        })
    }

    pub fn mission_token(&self) -> [u8; 4] {
        self.mission_token
    }

    pub fn frames(&self) -> &[RecFrame] {
        &self.frames
    }

    /// Camera byte installed immediately by the native state-2 playback
    /// entries when a recording payload exists. `None` represents the empty
    /// payload accepted by the RECL loader path.
    pub fn initial_camera(&self) -> Option<u8> {
        self.frames.first().map(|frame| frame.camera)
    }

    pub fn state(&self) -> OracleDemoState {
        self.state
    }

    pub fn read_frame(&self) -> usize {
        self.read_frame
    }

    /// Append one packed input generation in record mode. Camera bytes are
    /// captured verbatim with the control dword pair. When the oracle write
    /// offset has reached 0x12318, the next append attempt silently disables
    /// recording; the final capacity frame itself is writable.
    pub fn record_input_generation(&mut self, control: OracleControlFrame, camera: u8) -> RecordWriteResult {
        if !self.state.is_recording() {
            return RecordWriteResult::NotRecording;
        }
        if self.frames.len() >= OracleRec::MAX_FRAMES {
            self.state = OracleDemoState::Inactive;
            return RecordWriteResult::Full;
        }
        let frame = self.frames.len();
        self.frames.push(RecFrame { control, camera });
        RecordWriteResult::Written { frame, at_capacity: self.frames.len() == OracleRec::MAX_FRAMES }
    }

    /// Pack and append one live semantic input generation. `stress` is the
    /// player airframe overtorque integrator visible to the oracle input
    /// mapper at the generation boundary. The caller must already have
    /// accumulated generation-rate event counts; this method deliberately
    /// does not sample wall-clock time or guess host key latency.
    pub fn record_semantic_input_generation(
        &mut self,
        input: &OracleGenerationInput,
        tuning: &crate::config::FlightTuning,
        stress: i32,
        camera: u8,
    ) -> RecordWriteResult {
        let control = pack_oracle_generation_control(input, tuning.flight_model, &tuning.assists, stress);
        self.record_input_generation(control, camera)
    }

    /// Consume one playback generation exactly as the recording branch of
    /// `FUN_004acd26` does. State 2 force-installs the recorded camera byte;
    /// state 6 writes the viewer's live camera byte back into the in-memory
    /// recording before advancing the read offset.
    pub fn consume_playback_generation(&mut self, live_camera: u8) -> PlaybackConsumeResult {
        if !self.state.is_playback() {
            return PlaybackConsumeResult::NotPlayback;
        }
        if self.read_frame >= self.frames.len() {
            return PlaybackConsumeResult::EndOfRecording;
        }
        let generation = self.read_frame;
        let mut frame = self.frames[generation];
        match self.state {
            OracleDemoState::PlaybackRecordedCamera => {
                if frame.camera > MAX_CAMERA_MODE {
                    return PlaybackConsumeResult::CorruptedCamera { generation, camera: frame.camera };
                }
            }
            OracleDemoState::PlaybackLiveCamera => {
                frame.camera = live_camera;
                self.frames[generation].camera = live_camera;
            }
            OracleDemoState::Inactive | OracleDemoState::Record => unreachable!(),
        }
        self.read_frame += 1;
        PlaybackConsumeResult::Frame { generation, frame }
    }

    /// Convert active playback into record mode at the current read offset.
    /// Generations after the cut are truncated; generations already consumed
    /// remain as the recording prefix. The restoration masks come from the
    /// last consumed generation (the oracle's post-increment `+5/+6` byte
    /// accesses), preserving weapon class and targeting/feature mode bits so
    /// the control transition is seamless.
    pub fn takeover(&mut self) -> Option<TakeoverRestore> {
        if !self.state.is_playback() {
            return None;
        }
        if self.read_frame == 0 {
            self.frames.clear();
            self.state = OracleDemoState::Record;
            return Some(TakeoverRestore {
                fresh_recording: true,
                retained_frames: 0,
                weapon_class: 0,
                targeting_mode_mask: 0,
                control_feature_mask: 0,
                neutral_collective_internal: NEUTRAL_COLLECTIVE_INTERNAL,
            });
        }
        let restore = self.frames[self.read_frame - 1].control.bytes;
        self.frames.truncate(self.read_frame);
        self.state = OracleDemoState::Record;
        Some(TakeoverRestore {
            fresh_recording: false,
            retained_frames: self.frames.len(),
            weapon_class: restore[7] & WEAPON_CLASS_MASK,
            targeting_mode_mask: restore[7] & TARGETING_MODE_RESTORE_MASK,
            control_feature_mask: restore[6] & CONTROL_FEATURE_RESTORE_MASK,
            neutral_collective_internal: NEUTRAL_COLLECTIVE_INTERNAL,
        })
    }

    pub fn recording(&self) -> OracleRec {
        OracleRec::new(self.mission_token, self.frames.clone())
    }

    /// Serialize exactly the bytes RECW writes: header plus the current
    /// recording prefix. No end padding is emitted.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.recording().to_bytes()
    }
}

/// One input generation spans twelve nominal 60 Hz simulation ticks.
pub const TICKS_PER_INPUT_GENERATION: i64 = 12;

/// Generation consumed when a completed mission tick is on the oracle input
/// schedule. Generation zero is the startup preload at completed tick zero;
/// generation `G >= 1` is consumed when tick `12 * (G + 1)` has completed.
pub fn playback_consumption_at_completed_tick(completed_tick: i64) -> Option<usize> {
    if completed_tick == 0 {
        return Some(0);
    }
    if completed_tick >= 2 * TICKS_PER_INPUT_GENERATION && completed_tick % TICKS_PER_INPUT_GENERATION == 0 {
        Some((completed_tick / TICKS_PER_INPUT_GENERATION - 1) as usize)
    } else {
        None
    }
}

/// Generation first applied to an upcoming integration tick after the input
/// ring delay. Every generation - including the startup-consumed generation
/// zero - first affects integration at tick `12 * (G + 2)`: the object
/// control record carries the PLYR-hook constructor seed through tick 23
/// and generation zero's merge lands at tick 24.
pub fn playback_application_at_upcoming_tick(upcoming_tick: i64) -> Option<usize> {
    if upcoming_tick >= 2 * TICKS_PER_INPUT_GENERATION && upcoming_tick % TICKS_PER_INPUT_GENERATION == 0 {
        Some((upcoming_tick / TICKS_PER_INPUT_GENERATION - 2) as usize)
    } else {
        None
    }
}

/// A playback frame released into the object-control path for one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppliedPlaybackFrame {
    pub generation: usize,
    pub frame: RecFrame,
    pub startup_preload: bool,
}

/// Consumption event produced after a completed simulation tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackConsumption {
    None,
    /// A generation entered the input ring at this completed-tick boundary.
    /// State-2 hosts must install `frame.camera` immediately here; camera
    /// consumption is not delayed with the control-ring application.
    Consumed { generation: usize, frame: RecFrame },
    EndOfRecording,
    CorruptedCamera { generation: usize, camera: u8 },
}

#[derive(Debug, Clone, Copy)]
struct PendingPlaybackFrame {
    generation: usize,
    frame: RecFrame,
    release_tick: i64,
    startup: bool,
}

/// Deterministic playback pump separating oracle consumption and application.
///
/// `begin_tick` is called immediately before integrating the next simulation
/// tick and returns the generation to merge into the object-control latch.
/// `end_tick` is called after that integration completes and performs the
/// input-ring consumption due at the completed tick. This models the proven
/// startup preload plus one-generation ring delay without hiding the two
/// distinct timestamps in a single frame index.
#[derive(Debug, Clone)]
pub struct OracleReplayPump {
    demo: OracleDemo,
    mission_tick: i64,
    startup_consumed: bool,
    pending: Option<PendingPlaybackFrame>,
    finished: bool,
    corrupted_camera: Option<(usize, u8)>,
}

impl OracleReplayPump {
    pub fn new(demo: OracleDemo) -> Self {
        Self {
            demo,
            mission_tick: 0,
            startup_consumed: false,
            pending: None,
            finished: false,
            corrupted_camera: None,
        }
    }

    pub fn demo(&self) -> &OracleDemo {
        &self.demo
    }

    /// Mutable access needed after TAKE: the pump must stay alive so a
    /// consumed-but-not-yet-applied ring frame can release, while the
    /// converted record-mode buffer accepts subsequent live generations.
    pub fn demo_mut(&mut self) -> &mut OracleDemo {
        &mut self.demo
    }

    pub fn into_demo(self) -> OracleDemo {
        self.demo
    }

    pub fn mission_tick(&self) -> i64 {
        self.mission_tick
    }

    /// True while a consumed generation is still waiting for its input-ring
    /// application tick. TAKE keeps this frame alive even though the demo
    /// state has already converted back to recording.
    pub fn has_pending_frame(&self) -> bool {
        self.pending.is_some()
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Corrupted state-2 camera evidence encountered at either the startup
    /// preload or a later consumption boundary, as `(generation, camera)`.
    /// The startup preload cannot report this through `end_tick`, so hosts
    /// must inspect this after `begin_tick` when accepting unvalidated RECL
    /// data.
    pub fn corrupted_camera(&self) -> Option<(usize, u8)> {
        self.corrupted_camera
    }

    /// Select the frame applied to the upcoming integration tick. State-6
    /// camera writeback does not happen here unless generation zero is being
    /// consumed at startup; normal writeback happens at the later
    /// consumption boundary in `end_tick`.
    pub fn begin_tick(&mut self, live_camera: u8) -> Option<AppliedPlaybackFrame> {
        let upcoming_tick = self.mission_tick + 1;
        if self.demo.state().is_playback() && !self.startup_consumed {
            self.startup_consumed = true;
            match self.demo.consume_playback_generation(live_camera) {
                // Generation zero enters the same input ring as every later
                // generation: the control record still shows the PLYR-hook
                // constructor state through the first distributor boundary,
                // and the merge lands at tick 12*(0+2) = 24 - one ring
                // boundary behind consumption, proven by the layout-5
                // control-record lane staying seed-only through tick 23.
                PlaybackConsumeResult::Frame { generation, frame } if generation == 0 => {
                    self.pending = Some(PendingPlaybackFrame {
                        generation,
                        frame,
                        release_tick: TICKS_PER_INPUT_GENERATION * (generation as i64 + 2),
                        startup: true,
                    });
                }
                PlaybackConsumeResult::EndOfRecording => self.finished = true,
                PlaybackConsumeResult::CorruptedCamera { generation, camera } => {
                    self.finished = true;
                    self.corrupted_camera = Some((generation, camera));
                }
                _ => {}
            }
        }
        if self.pending.is_some_and(|pending| pending.release_tick == upcoming_tick) {
            let pending = self.pending.take().expect("release-tested pending frame missing");
            return Some(AppliedPlaybackFrame {
                generation: pending.generation,
                frame: pending.frame,
                startup_preload: pending.startup,
            });
        }
        None
    }

    /// Complete one integrated tick and consume any generation due at this
    /// mission-tick boundary. The consumed frame is held in the input ring
    /// until its application tick `12 * (G + 2)`.
    pub fn end_tick(&mut self, live_camera: u8) -> PlaybackConsumption {
        self.mission_tick += 1;
        if !self.demo.state().is_playback() {
            return PlaybackConsumption::None;
        }
        let Some(expected_generation) = playback_consumption_at_completed_tick(self.mission_tick) else {
            return PlaybackConsumption::None;
        };
        // Generation zero was consumed by the startup preload. Later
        // generations are consumed exactly once, in order.
        if expected_generation != self.demo.read_frame() {
            return PlaybackConsumption::None;
        }
        match self.demo.consume_playback_generation(live_camera) {
            PlaybackConsumeResult::Frame { generation, frame } => {
                self.pending = Some(PendingPlaybackFrame {
                    generation,
                    frame,
                    release_tick: TICKS_PER_INPUT_GENERATION * (generation as i64 + 2),
                    startup: false,
                });
                PlaybackConsumption::Consumed { generation, frame }
            }
            PlaybackConsumeResult::EndOfRecording => {
                self.finished = true;
                PlaybackConsumption::EndOfRecording
            }
            PlaybackConsumeResult::CorruptedCamera { generation, camera } => {
                self.finished = true;
                self.corrupted_camera = Some((generation, camera));
                PlaybackConsumption::CorruptedCamera { generation, camera }
            }
            PlaybackConsumeResult::NotPlayback => PlaybackConsumption::None,
        }
    }

    /// TAKE/Alt+T: convert playback to recording at the current read offset.
    /// A consumed-but-not-yet-applied input-ring frame is part of the retained
    /// prefix and remains pending here, matching the oracle ordering where
    /// the read offset has already advanced when takeover truncates the buffer.
    pub fn takeover(&mut self) -> Option<TakeoverRestore> {
        self.demo.takeover()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecParseError {
    TooShort,
    BadMagic,
    Misaligned,
    TooManyFrames,
}

impl std::fmt::Display for RecParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecParseError::TooShort => write!(f, "recording is shorter than the 8-byte header"),
            RecParseError::BadMagic => write!(f, "recording does not start with C3rm"),
            RecParseError::Misaligned => write!(f, "recording payload is not aligned to 9-byte frames"),
            RecParseError::TooManyFrames => write!(f, "recording exceeds the oracle 8280-frame capacity"),
        }
    }
}
impl std::error::Error for RecParseError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic(frame_count: usize) -> Vec<u8> {
        let mut data = b"C3rmc1m1".to_vec();
        for index in 0..frame_count {
            data.extend_from_slice(&[index as u8, 0xfe, 2, 0x80, 0x21, 0, 0xe4, 0x88, 0]);
        }
        data
    }

    #[test]
    fn parses_header_frames_and_signed_control_bytes() {
        let recording = OracleRec::parse(&synthetic(2)).unwrap();
        assert_eq!(recording.mission_stem(), "C1M1");
        assert_eq!(recording.frames.len(), 2);
        let control = recording.frames[1].control.control_frame();
        assert_eq!(control.roll_cyclic, 1);
        assert_eq!(control.pitch_cyclic, -2);
        assert_eq!(control.pedal, 2);
        assert_eq!(control.collective, 0x80);
        assert_eq!(control.control_flags, 0xe4);
        assert_eq!(control.response_flags, 0x88);
        assert_eq!(recording.frames[1].control.fire_quanta(), 1);
        assert_eq!(recording.frames[1].control.target_scan_quanta(), 2);
    }

    #[test]
    fn rejects_misaligned_bad_magic_and_preserves_camera_for_mode_validation() {
        assert_eq!(OracleRec::parse(b"C3"), Err(RecParseError::TooShort));
        let mut bad = synthetic(1);
        bad[0] = b'X';
        assert_eq!(OracleRec::parse(&bad), Err(RecParseError::BadMagic));
        assert_eq!(OracleRec::parse(&synthetic(1)[..10]), Err(RecParseError::Misaligned));
        let mut out_of_range_camera = synthetic(1);
        out_of_range_camera[16] = 0x18;
        assert_eq!(OracleRec::parse(&out_of_range_camera).unwrap().frames[0].camera, 0x18);
    }

    #[test]
    fn special_command_uses_byte5_low_bit_and_first_dword_parameter() {
        let frame = OracleControlFrame::new([0x78, 0x56, 0x34, 0x12, 0, 0x19, 0, 0]);
        assert_eq!(frame.command_tag(), Some(0xc));
        assert_eq!(frame.command_parameter(), 0x12345678);
        assert_eq!(
            frame.special_command(),
            Some(OracleSpecialCommand { tag: 0xc, parameter: 0x12345678 })
        );
    }

    #[test]
    fn special_command_physics_frame_neutralizes_only_parameter_bytes() {
        let frame = OracleControlFrame::new([0x7f, 0x80, 0xfe, 0xff, 0x21, 0x1b, 0x94, 0x8b]);
        let control = frame.physics_control_frame();
        assert_eq!(control.roll_cyclic, 0);
        assert_eq!(control.pitch_cyclic, 0);
        assert_eq!(control.pedal, 0);
        assert_eq!(control.collective, 0x80);
        assert_eq!(control.control_flags, 0x94);
        assert_eq!(control.response_flags, 0x8b);
        assert_eq!(frame.fire_quanta(), 1);
        assert_eq!(frame.target_scan_quanta(), 2);
    }

    #[test]
    fn exposes_actuator_feature_targeting_and_weapon_bits() {
        let frame = OracleControlFrame::new([0, 0, 0, 0x80, 0, 0xe0, 0xf7, 0xf3]);
        assert!(frame.gear_pulse());
        assert!(frame.rotor_pulse());
        assert!(frame.stores_pulse());
        assert!(frame.external_altitude_lock());
        assert!(frame.vertical_stabilizer());
        assert!(frame.hover_hold());
        assert!(frame.trigger_held());
        assert_eq!(frame.weapon_class(), 3);
        assert!(frame.target_break());
        assert!(frame.target_memory_scan());
        assert!(frame.target_memory_mode());
        assert!(frame.target_priority_mode());
        assert_eq!(frame.waypoint_cycle_bits(), 0xe0);
    }

    #[test]
    fn accepts_capacity_and_rejects_one_past_capacity() {
        assert_eq!(OracleRec::parse(&synthetic(OracleRec::MAX_FRAMES)).unwrap().frames.len(), 8280);
        assert_eq!(
            OracleRec::parse(&synthetic(OracleRec::MAX_FRAMES + 1)),
            Err(RecParseError::TooManyFrames)
        );
    }

    #[test]
    fn serialization_is_byte_exact_round_trip() {
        let bytes = synthetic(3);
        let recording = OracleRec::parse(&bytes).unwrap();
        assert_eq!(recording.to_bytes(), bytes);
        assert_eq!(OracleRec::parse(&recording.to_bytes()).unwrap(), recording);

        let compact = OracleRec::new(
            *b"c1m4",
            vec![RecFrame { control: OracleControlFrame::new([1, 2, 3, 4, 5, 6, 7, 8]), camera: 9 }],
        );
        assert_eq!(
            compact.to_bytes(),
            vec![
                b'C', b'3', b'r', b'm', b'c', b'1', b'm', b'4',
                1, 2, 3, 4, 5, 6, 7, 8, 9,
            ]
        );
    }

    #[test]
    fn generation_packing_emits_post_assist_control_bytes() {
        let input = OracleGenerationInput {
            flight: crate::flight::FlightInput {
                pitch: 0x3fc,
                roll: 0x3fc,
                yaw: -0x3fc,
                collective: 0x3ff,
                right_shift: false,
            },
            fire_events: 3,
            target_scan_events: 2,
            waypoint_events: 2,
            map_zoom_in: true,
            map_zoom_out: false,
            map_mode: 0x10,
            trigger_held: true,
            ctrl_held: true,
            altitude_lock: true,
            gear_pulse: true,
            rotor_pulse: false,
            stores_pulse: true,
            weapon_class: 5,
            target_break: true,
            target_memory_scan: false,
            target_memory_mode: true,
            target_priority_mode: true,
            special_command: None,
        };
        let frame = pack_oracle_generation_control(
            &input,
            crate::config::FlightModel::Advanced,
            &crate::config::PilotAssists::from_bits(0),
            0,
        );
        assert_eq!(
            frame.bytes,
            [0x7f, 0x81, 0x81, 0xff, 0x23, 0x52, 0x9d, 0xdd],
            "post-assist axes/counts/feature bits pack into the oracle dword pair"
        );
    }

    #[test]
    fn generation_packing_special_command_replaces_only_first_dword_and_byte5() {
        let input = OracleGenerationInput {
            fire_events: 1,
            target_scan_events: 2,
            trigger_held: true,
            weapon_class: 4,
            special_command: Some(OracleSpecialCommand { tag: 0x0d, parameter: 0x12345678 }),
            ..OracleGenerationInput::default()
        };
        let frame = pack_oracle_generation_control(
            &input,
            crate::config::FlightModel::Advanced,
            &crate::config::PilotAssists::from_bits(0),
            0,
        );
        assert_eq!(&frame.bytes[..4], &[0x78, 0x56, 0x34, 0x12]);
        assert_eq!(frame.bytes[4], 0x21);
        assert_eq!(frame.bytes[5], 0x1b);
        assert_eq!(frame.bytes[6] & 0x80, 0x80);
        assert_eq!(frame.bytes[7] & 0x0f, 0x0c, "weapon class plus advanced response bit");
    }

    #[test]
    fn nonparameter_special_command_retains_packed_axes() {
        let input = OracleGenerationInput {
            flight: crate::flight::FlightInput { collective: 0x200, ..crate::flight::FlightInput::default() },
            special_command: Some(OracleSpecialCommand {
                tag: OracleControlFrame::COMMAND_END_MISSION,
                parameter: 0xdead_beef,
            }),
            ..OracleGenerationInput::default()
        };
        let frame = pack_oracle_generation_control(
            &input,
            crate::config::FlightModel::Advanced,
            &crate::config::PilotAssists::from_bits(0),
            0,
        );
        assert_eq!(&frame.bytes[..4], &[0, 0, 0, 0x80], "tag 0x0f does not overwrite the mapper axes");
        assert_eq!(frame.bytes[5], 0x1f);
    }

    #[test]
    fn recorder_appends_frames_and_serializes_current_prefix() {
        let mut demo = OracleDemo::new_recording(*b"c1m1");
        assert_eq!(demo.state().oracle_byte(), 1);
        let control = OracleControlFrame::new([0xaa, 1, 2, 0x80, 0x12, 0, 0xe0, 0x48]);
        assert_eq!(
            demo.record_input_generation(control, 7),
            RecordWriteResult::Written { frame: 0, at_capacity: false }
        );
        assert_eq!(demo.frames().len(), 1);
        let bytes = demo.to_bytes();
        assert_eq!(&bytes[..8], b"C3rmc1m1");
        assert_eq!(&bytes[8..17], &[0xaa, 1, 2, 0x80, 0x12, 0, 0xe0, 0x48, 7]);
    }

    #[test]
    fn semantic_recorder_packs_before_appending() {
        let mut demo = OracleDemo::new_recording(*b"c1m1");
        let input = OracleGenerationInput {
            flight: crate::flight::FlightInput { collective: 0x200, ..crate::flight::FlightInput::default() },
            fire_events: 2,
            ..OracleGenerationInput::default()
        };
        let tuning = crate::config::FlightTuning::oracle();
        assert!(matches!(
            demo.record_semantic_input_generation(&input, &tuning, 0, 4),
            RecordWriteResult::Written { frame: 0, .. }
        ));
        assert_eq!(
            demo.frames()[0].control,
            pack_oracle_generation_control(&input, tuning.flight_model, &tuning.assists, 0)
        );
        assert_eq!(demo.frames()[0].camera, 4);
    }

    #[test]
    fn recorder_accepts_capacity_then_next_append_silently_disables() {
        let mut demo = OracleDemo::new_recording(*b"c1m1");
        let control = OracleControlFrame::default();
        for index in 0..OracleRec::MAX_FRAMES {
            assert_eq!(
                demo.record_input_generation(control, 0),
                RecordWriteResult::Written { frame: index, at_capacity: index + 1 == OracleRec::MAX_FRAMES }
            );
        }
        assert_eq!(demo.state(), OracleDemoState::Record, "the capacity frame itself is writable");
        assert_eq!(demo.record_input_generation(control, 0), RecordWriteResult::Full);
        assert_eq!(demo.state(), OracleDemoState::Inactive);
        assert_eq!(demo.to_bytes().len(), OracleRec::HEADER_LEN + OracleRec::MAX_FRAMES * OracleRec::FRAME_LEN);
    }

    fn playback_recording(cameras: &[u8]) -> OracleRec {
        OracleRec::new(
            *b"c1m1",
            cameras
                .iter()
                .enumerate()
                .map(|(index, camera)| RecFrame {
                    control: OracleControlFrame::new([index as u8, 0, 0, 0x80, 0, 0, 0x70, 0xc5]),
                    camera: *camera,
                })
                .collect(),
        )
    }

    #[test]
    fn recorded_camera_playback_preserves_bytes_and_live_camera_playback_rewrites_camera() {
        let recorded = OracleDemo::start_playback(playback_recording(&[3, 4]), DemoPlaybackMode::RecordedCamera).unwrap();
        assert_eq!(recorded.state().oracle_byte(), 2);
        let mut recorded = recorded;
        assert_eq!(
            recorded.consume_playback_generation(9),
            PlaybackConsumeResult::Frame {
                generation: 0,
                frame: RecFrame { control: playback_recording(&[3]).frames[0].control, camera: 3 },
            }
        );
        assert_eq!(recorded.frames()[0].camera, 3);

        let mut live = OracleDemo::start_playback(playback_recording(&[3, 4]), DemoPlaybackMode::LiveCamera).unwrap();
        assert_eq!(live.state().oracle_byte(), 6);
        let PlaybackConsumeResult::Frame { frame, .. } = live.consume_playback_generation(9) else {
            panic!("live-camera playback must consume generation zero");
        };
        assert_eq!(frame.camera, 9);
        assert_eq!(live.frames()[0].camera, 9, "REVP writes the viewer camera into memory");
    }

    #[test]
    fn playback_start_validation_rejects_empty_and_bad_initial_camera() {
        assert!(matches!(
            OracleDemo::start_playback(OracleRec::new(*b"c1m1", Vec::new()), DemoPlaybackMode::RecordedCamera),
            Err(PlaybackStartError::EmptyRecording)
        ));
        assert!(matches!(
            OracleDemo::start_playback(playback_recording(&[0x18]), DemoPlaybackMode::RecordedCamera),
            Err(PlaybackStartError::BadInitialCamera { camera: 0x18 })
        ));
    }

    #[test]
    fn recl_loader_enters_state2_without_recp_startup_validation() {
        let mut empty = OracleDemo::start_recl(OracleRec::new(*b"c1m1", Vec::new()));
        assert_eq!(empty.state(), OracleDemoState::PlaybackRecordedCamera);
        assert_eq!(empty.consume_playback_generation(0), PlaybackConsumeResult::EndOfRecording);

        let mut corrupt = OracleDemo::start_recl(playback_recording(&[0x18]));
        assert_eq!(
            corrupt.consume_playback_generation(0),
            PlaybackConsumeResult::CorruptedCamera { generation: 0, camera: 0x18 }
        );
    }

    #[test]
    fn pump_reports_startup_camera_corruption() {
        let demo = OracleDemo::start_recl(playback_recording(&[0x18]));
        let mut pump = OracleReplayPump::new(demo);
        assert_eq!(pump.begin_tick(0), None);
        assert_eq!(pump.corrupted_camera(), Some((0, 0x18)));
        assert!(pump.finished());
    }

    #[test]
    fn takeover_truncates_at_read_offset_and_restores_last_consumed_control_bits() {
        let mut demo = OracleDemo::start_playback(playback_recording(&[1, 2, 3]), DemoPlaybackMode::RecordedCamera).unwrap();
        assert!(matches!(demo.consume_playback_generation(0), PlaybackConsumeResult::Frame { generation: 0, .. }));
        assert!(matches!(demo.consume_playback_generation(0), PlaybackConsumeResult::Frame { generation: 1, .. }));

        let restore = demo.takeover().unwrap();
        assert!(!restore.fresh_recording);
        assert_eq!(restore.retained_frames, 2);
        assert_eq!(restore.weapon_class, 5);
        assert_eq!(restore.targeting_mode_mask, 0xc0);
        assert_eq!(restore.control_feature_mask, 0x70);
        assert_eq!(restore.neutral_collective_internal, 0x200);
        assert_eq!(demo.state(), OracleDemoState::Record);
        assert_eq!(demo.frames().len(), 2);

        let live = OracleControlFrame::new([9, 9, 9, 0x80, 0, 0, 0, 0]);
        assert!(matches!(demo.record_input_generation(live, 6), RecordWriteResult::Written { frame: 2, .. }));
        assert_eq!(demo.frames().len(), 3, "live input continues at the takeover cut offset");
        assert_eq!(demo.frames()[2].control, live);
    }

    #[test]
    fn takeover_before_generation_zero_is_a_fresh_recording() {
        let mut demo = OracleDemo::start_playback(playback_recording(&[1, 2]), DemoPlaybackMode::RecordedCamera).unwrap();
        let restore = demo.takeover().unwrap();
        assert!(restore.fresh_recording);
        assert_eq!(restore.retained_frames, 0);
        assert!(demo.frames().is_empty());
        assert_eq!(demo.state(), OracleDemoState::Record);
    }

    #[test]
    fn cadence_helpers_encode_consumption_before_application_ring_delay() {
        assert_eq!(playback_consumption_at_completed_tick(0), Some(0));
        assert_eq!(playback_consumption_at_completed_tick(12), None);
        assert_eq!(playback_consumption_at_completed_tick(24), Some(1));
        assert_eq!(playback_consumption_at_completed_tick(36), Some(2));
        assert_eq!(playback_application_at_upcoming_tick(1), None);
        assert_eq!(playback_application_at_upcoming_tick(12), None);
        assert_eq!(playback_application_at_upcoming_tick(24), Some(0));
        assert_eq!(playback_application_at_upcoming_tick(36), Some(1));
        assert_eq!(playback_application_at_upcoming_tick(48), Some(2));
    }

    #[test]
    fn replay_pump_consumes_zero_at_startup_and_applies_it_at_tick24() {
        let demo = OracleDemo::start_playback(playback_recording(&[1, 2, 3]), DemoPlaybackMode::RecordedCamera).unwrap();
        let mut pump = OracleReplayPump::new(demo);
        assert_eq!(
            pump.begin_tick(0),
            None,
            "generation zero is consumed at startup but rides the input ring to tick 24"
        );

        for _ in 0..23 {
            assert_eq!(pump.end_tick(0), PlaybackConsumption::None);
        }
        let applied = pump.begin_tick(0).unwrap();
        assert_eq!(applied.generation, 0);
        assert!(applied.startup_preload);
        assert_eq!(pump.mission_tick() + 1, 24);

        assert!(matches!(
            pump.end_tick(0),
            PlaybackConsumption::Consumed { generation: 1, frame } if frame.camera == 2
        ));
        assert_eq!(pump.mission_tick(), 24);

        for _ in 0..11 {
            assert_eq!(pump.begin_tick(0), None, "generation one is consumed but not yet applied");
            assert_eq!(pump.end_tick(0), PlaybackConsumption::None);
        }
        let applied = pump.begin_tick(0).unwrap();
        assert_eq!(applied.generation, 1);
        assert!(!applied.startup_preload);
        assert_eq!(pump.mission_tick() + 1, 36);
    }

    #[test]
    fn pump_takeover_retains_pending_ring_frame_and_allows_live_append() {
        let demo = OracleDemo::start_playback(playback_recording(&[1, 2, 3]), DemoPlaybackMode::RecordedCamera).unwrap();
        let mut pump = OracleReplayPump::new(demo);
        assert_eq!(
            pump.begin_tick(0),
            None,
            "startup consumes generation zero into the input ring without applying it"
        );
        for _ in 0..23 {
            pump.end_tick(0);
        }
        assert!(matches!(
            pump.end_tick(0),
            PlaybackConsumption::Consumed { generation: 1, frame } if frame.camera == 2
        ));

        let restore = pump.takeover().unwrap();
        assert_eq!(restore.retained_frames, 2);
        let live = OracleControlFrame::new([7, 6, 5, 0x80, 0, 0, 0, 0]);
        assert!(matches!(
            pump.demo_mut().record_input_generation(live, 2),
            RecordWriteResult::Written { frame: 2, .. }
        ));

        for _ in 0..11 {
            assert_eq!(pump.begin_tick(0), None);
            assert_eq!(pump.end_tick(0), PlaybackConsumption::None);
        }
        let applied = pump.begin_tick(0).unwrap();
        assert_eq!(applied.generation, 1, "the pre-takeover ring entry still releases at tick 36");
        assert_eq!(pump.demo().frames()[2].control, live);
    }
}
