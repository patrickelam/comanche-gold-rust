//! Trigger runtime - rule evaluation with the oracle's once-only edge-byte
//! semantics.
//!
//! Behavioral requirements from `docs/specs/trigger-verbs-spec.md` and
//! `docs/specs/trigger-timing-analysis.md`:
//!
//! - conditions return bool, combined left-to-right by connectives
//! - edge-gated actions write a nonzero per-rule state byte when they fire;
//!   nothing clears that byte when the combined condition later goes false,
//!   so edge actions are once-only until mission reset
//! - exception: SQUA is not edge-triggered, repeats on per-rule cooldown
//! - PLAY/PEND/SQUA share one logical trigger-audio allocation; a busy
//!   allocation defers before latch/arm/cooldown state is consumed
//! - TIME compares operand (pre-scaled to ticks) against the mission tick
//! - TAIR/TGND use the runtime's 128-tick current-target validation cache
//!   plus the oracle target object-flag gates

use crate::trigger::{Connective, Rule, SoundName, UnitRef, Verb};

/// World state the evaluator queries - implemented by cg-core. Queries are
/// reads except `consume_wingman_event`, whose oracle semantics deliberately
/// clear a consume-once mailbox; implementors normally use interior
/// mutability because rule evaluation borrows the world immutably. Actions
/// are emitted as events the world consumes.
pub trait WorldState {
    fn mission_tick(&self) -> i64;
    /// Ticks since the CLEA baseline for this rule's counter.
    fn counter_elapsed(&self) -> i64;
    fn unit_alive(&self, unit: UnitRef) -> bool;
    fn unit_intact(&self, unit: UnitRef) -> bool;
    fn unit_destroyed(&self, unit: UnitRef) -> bool;
    /// Oracle dword death-bookkeeping count for this unit. The default keeps
    /// minimal test worlds valid; simulation worlds override it.
    fn unit_kill_count(&self, _unit: UnitRef) -> i64 {
        0
    }
    /// Oracle dword initial-population table entry. A negative value means
    /// the adapter has not yet exposed the table and the legacy boolean
    /// methods are used for ALIV/DEST instead.
    fn unit_initial_population(&self, _unit: UnitRef) -> i64 {
        -1
    }
    /// Sticky group damage-event byte read by ATTA.
    fn unit_attacked(&self, _unit: UnitRef) -> bool {
        false
    }
    /// Sticky group target-acquisition byte read by SEES. The byte is written
    /// at the same scan-lock site as the relational ENCO bits, so adapters
    /// that expose only the relational bitmap can use this row-wise fallback;
    /// adapters with the actual byte should override it directly.
    fn unit_acquired(&self, unit: UnitRef) -> bool {
        (0..64).any(|candidate| self.visibility(unit, UnitRef(candidate)))
    }
    fn group_eliminated(&self, unit: UnitRef) -> bool;
    /// Oracle ground-plane octagonal distance to a zero-filled position-table
    /// entry. Implementors must reindex object entries every 32 ticks after
    /// trigger evaluation; unpopulated entries read as position (0,0).
    fn distance_to(&self, unit: UnitRef) -> i64;
    fn player_altitude(&self) -> i64;
    /// Oracle object-speed dword, not a host-computed Euclidean speed.
    fn object_speed(&self) -> i64;
    /// Relational ENCO bitmap bit for observer `observer`, target `target`.
    fn visibility(&self, observer: UnitRef, target: UnitRef) -> bool;
    /// Sticky WAYP bitmap bit `(mover, designator)` written by the narrow
    /// occupied A/J waypoint-block scan at effective `(tick & 0x37) == 0`.
    fn waypoint_reached(&self, unit: UnitRef, target: UnitRef) -> bool;
    /// Whether the player is facing the addressed object or virtual waypoint
    /// within the oracle's wrapped `(diff + 0x1fffffe0) u<= 0x3fffffc0` cone.
    fn facing(&self, target: UnitRef) -> bool;
    /// Current target object-table slot read from the player object's oracle
    /// target slot (`DAT_0048ad80`), negative when no target is selected.
    /// TAIR/TGND reject the negative sentinel before all other validation.
    fn target_object_slot(&self) -> i64 {
        -1
    }
    /// Oracle object flag byte/bits of the current target used by TAIR/TGND.
    /// Implementors return zero when no target is selected.
    fn target_object_flags(&self) -> u32 {
        0
    }
    /// Raw oracle gear dword; GEAR is true at or above 0x40000000.
    fn gear_value(&self) -> i64;
    fn ammo_rockets(&self) -> i64;
    fn ammo_hellfire(&self) -> i64;
    fn ammo_stinger(&self) -> i64;
    /// Player-platform capability gates for ROCK/HELL/STIN. Defaults preserve
    /// legacy test worlds; sim adapters must override them from the platform.
    fn has_rocket_capability(&self) -> bool {
        true
    }
    fn has_hellfire_capability(&self) -> bool {
        true
    }
    fn has_stinger_capability(&self) -> bool {
        true
    }
    /// Artillery-rounds byte read by ARTI.
    fn artillery_rounds(&self) -> i64 {
        0
    }
    /// Consume-once wingman mailbox test. Returns true only when the mailbox
    /// currently equals `id`; on true the implementor clears the mailbox.
    fn consume_wingman_event(&self, _id: i64) -> bool {
        false
    }
    /// Remaining player hull. Hull counts downward as damage accrues.
    fn player_hull(&self) -> i64;
    /// Hull dword at DAMA's anomalous unscaled oracle address
    /// `player_index + 0x46cd80`. The fallback is correct for player slot 0.
    fn player_hull_unscaled(&self) -> i64 {
        self.player_hull()
    }
    /// Player weapon byte low-bit state used by WEAP equality.
    fn weapon_state(&self) -> i64;
}

/// Effects the runtime emits for the world to consume. Deliberately
/// behavior-level: the evaluator never mutates the world directly.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Win,
    Lose,
    End,
    Text { id: i64 },
    /// `trigger` identifies the serialized trigger-audio allocation. Other
    /// sim events reuse this variant for independent effect voices.
    PlaySound { asset: SoundName, trigger: bool },
    /// Oracle ELIM: group destruction with one master-RNG draw per still-live
    /// object and a randomized countdown in 1..=256.
    Kill { unit: UnitRef },
    /// Oracle VAPO: group destruction with countdown 1 for every object.
    Vaporize { unit: UnitRef },
    Route { unit: UnitRef, route: i64 },
    SetAi { unit: UnitRef, ai: i64 },
    ClearCounter,
    Alert { level: i64 },
    /// Legacy extension retained for API compatibility. Oracle ATTA is a
    /// pure condition, so trigger evaluation never emits this variant.
    Attack { unit: UnitRef },
    FlashHud { slot: i64, duration_ticks: i64 },
}

/// One object scheduled for delayed destruction by ELIM/VAPO. The world
/// applying a plan must zero the object's hull before storing `countdown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DestructionCountdown {
    pub object_slot: u32,
    pub countdown: u32,
}

impl Effect {
    /// Destruction countdown selected by one oracle RNG value for one object.
    /// ELIM consumes one master-RNG draw per live group member and uses
    /// `(random & 0xff) + 1`; VAPO consumes no draw here and always uses 1.
    /// The world applies the countdown only to members whose hull was still
    /// positive, zeroing the hull first, in ascending object-slot scan order.
    pub fn destruction_countdown(&self, random: u32) -> Option<u32> {
        match self {
            Effect::Kill { .. } => Some((random & u32::from(u8::MAX)) + 1),
            Effect::Vaporize { .. } => Some(1),
            _ => None,
        }
    }

    /// Build the oracle-ordered destruction-countdown plan for one group.
    ///
    /// `members` is `(fixed object-table slot, hull_is_positive)` for every
    /// object in the addressed group. Slots outside the oracle's 2048-entry
    /// object domain cannot receive a countdown and are ignored. The plan is
    /// sorted into the ascending fixed-slot scan order; ELIM consumes one
    /// shared master-RNG draw for each positive-hull member, while VAPO
    /// consumes no draws. Non-destruction effects produce an empty plan.
    pub fn group_destruction_plan<I>(
        &self,
        members: I,
        rng_state: &mut u32,
    ) -> Vec<DestructionCountdown>
    where
        I: IntoIterator<Item = (u32, bool)>,
    {
        if !matches!(self, Effect::Kill { .. } | Effect::Vaporize { .. }) {
            return Vec::new();
        }
        let mut ordered: Vec<(u32, bool)> = members
            .into_iter()
            .filter(|&(slot, _)| slot < OBJECT_TABLE_SLOTS)
            .collect();
        ordered.sort_by_key(|&(slot, _)| slot);
        let mut out = Vec::new();
        for (slot, hull_positive) in ordered {
            if !hull_positive {
                continue;
            }
            let countdown = match self {
                Effect::Kill { .. } => {
                    let random = crate::ai::advance_oracle_rng(rng_state);
                    (random & u32::from(u8::MAX)) + 1
                }
                Effect::Vaporize { .. } => 1,
                _ => unreachable!(),
            };
            out.push(DestructionCountdown { object_slot: slot, countdown });
        }
        out
    }
}

/// Unified oracle position-table size: 160 waypoint-grid entries plus the
/// object-position namespace starting at 0xa0.
pub const POSITION_TABLE_ENTRIES: usize = 256;
/// First unified-table index in the object-position namespace.
pub const OBJECT_POSITION_BASE: u32 = 160;
/// Fixed object-table domain scanned by mission-object reindexing and by
/// group actions in the oracle.
pub const OBJECT_TABLE_SLOTS: u32 = 2_048;
/// Byte-verified WAYP proximity capture range in oracle position units.
pub const WAYPOINT_CAPTURE_RANGE: i64 = crate::fixed_math::position_units_for_feet(800) + 1;

/// True on the 32-mission-tick cadence used for trigger interpretation.
/// Object-position reindexing uses the same branch immediately after the
/// interpreter, never before it.
pub fn trigger_evaluation_due(tick: i64) -> bool {
    tick & 31 == 0
}

/// Convert mission-script waypoint cell coordinates into the signed dword
/// bit patterns used by oracle object-position tables.
pub fn script_waypoint_position(x: i32, z: i32) -> (i64, i64) {
    (
        i64::from(x.wrapping_shl(19)),
        i64::from(z.wrapping_shl(19)),
    )
}

/// Signed 32-bit wrapping object-position delta in the host's i64 lane.
pub fn wrapped_position_delta(delta: i64) -> i64 {
    crate::fixed_math::signed_dword(delta)
}

/// Oracle octagonal ground-plane distance in object-position units. The
/// absolute-value helper is the oracle's truncating sign-xor form: exact for
/// positive inputs and one low for negative inputs.
pub fn oracle_ground_distance(dx: i64, dz: i64) -> i64 {
    let dx = wrapped_position_delta(dx);
    let dz = wrapped_position_delta(dz);
    let abs_dx = dx ^ (dx >> 63);
    let abs_dz = dz ^ (dz >> 63);
    let major = abs_dx.max(abs_dz);
    let minor = abs_dx.min(abs_dz);
    major + 5 * (minor >> 4)
}

/// One live object sampled for the oracle mission-object reindex scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectPositionSample {
    /// Fixed object-table slot in `0..OBJECT_TABLE_SLOTS`.
    pub slot: u32,
    /// Mission-unit group byte that selects the object-position namespace entry.
    pub group: UnitRef,
    pub x: i64,
    pub z: i64,
    /// Oracle object flag bits; bit 0x01 is the active-object gate.
    pub flags: u32,
}

/// Oracle-shaped unified position table backing.
///
/// All entries are zero-filled. Occupancy is tracked separately only so the
/// WAYP scanner can implement its occupied-entry test; NEAR/FART/FACE-style
/// reads always see the zero-filled position value rather than an absent
/// entry. Waypoint-grid entries are static after mission installation. The
/// object namespace is written by the downward fixed-slot reindex scan, so
/// lower-numbered object slots win when several active objects share one
/// mission-unit group byte.
#[derive(Debug, Clone)]
pub struct OraclePositionTable {
    positions: [(i64, i64); POSITION_TABLE_ENTRIES],
    occupied: [bool; POSITION_TABLE_ENTRIES],
    a_waypoint_count: usize,
    j_waypoint_count: usize,
}

impl Default for OraclePositionTable {
    fn default() -> Self {
        Self::new()
    }
}

impl OraclePositionTable {
    pub fn new() -> Self {
        OraclePositionTable {
            positions: [(0, 0); POSITION_TABLE_ENTRIES],
            occupied: [false; POSITION_TABLE_ENTRIES],
            a_waypoint_count: 0,
            j_waypoint_count: 0,
        }
    }

    /// Mission-reset state: all unified-table values and occupancy vanish.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn install_block(&mut self, block_base: usize, points: &[(i64, i64)]) {
        for ordinal in 0..10usize {
            self.positions[block_base + ordinal] = (0, 0);
            self.occupied[block_base + ordinal] = false;
        }
        for (ordinal, &(x, z)) in points.iter().take(10).enumerate() {
            self.positions[block_base + ordinal] = (x, z);
            self.occupied[block_base + ordinal] = true;
        }
    }

    /// Install occupied A-block entries already converted to object-position
    /// units. At most ten entries exist in the oracle ten-per-letter grid.
    pub fn install_player_waypoints(&mut self, points: &[(i64, i64)]) {
        self.install_block(0, points);
        self.a_waypoint_count = points.len().min(10);
    }

    /// Install an NPC waypoint block B through P, already converted to
    /// object-position units. Returns false for letters outside A through P;
    /// A is accepted as the player block's ordinary grid location.
    pub fn install_npc_waypoints(&mut self, letter: u8, points: &[(i64, i64)]) -> bool {
        let letter = letter.to_ascii_lowercase();
        if !(b'a'..=b'p').contains(&letter) {
            return false;
        }
        let block_base = usize::from(letter - b'a') * 10;
        self.install_block(block_base, points);
        if letter == b'a' {
            self.a_waypoint_count = points.len().min(10);
        } else if letter == b'j' {
            self.j_waypoint_count = points.len().min(10);
        }
        true
    }

    /// Install mission-script waypoints, including the oracle <<19 conversion.
    /// This replaces the whole table and is therefore a mission-load/reset
    /// operation, not a per-tick refresh.
    pub fn install_script_mission_waypoints(&mut self, mission: &crate::mis::Mission) {
        self.reset();
        let player: Vec<(i64, i64)> = mission
            .waypoints
            .iter()
            .map(|waypoint| script_waypoint_position(waypoint.x, waypoint.y))
            .collect();
        self.install_player_waypoints(&player);
        for &(letter, ref points) in &mission.npc_waypoints {
            let converted: Vec<(i64, i64)> = points
                .iter()
                .map(|&(script_x, script_z)| script_waypoint_position(script_x, script_z))
                .collect();
            self.install_npc_waypoints(letter, &converted);
        }
    }

    /// Zero-filled oracle read of one unified position-table entry.
    pub fn position(&self, designator: UnitRef) -> (i64, i64) {
        self.positions
            .get(designator.0 as usize)
            .copied()
            .unwrap_or((0, 0))
    }

    /// Whether the entry is occupied for the WAYP scanner's narrow domain.
    pub fn occupied(&self, designator: UnitRef) -> bool {
        self.occupied
            .get(designator.0 as usize)
            .copied()
            .unwrap_or(false)
    }

    /// Occupied entries in the byte-decoded WAYP scan domain: the occupied
    /// prefix of A-block entries 0..9 and J-block entries 90..99. B-I, K-P,
    /// and the object-position namespace are deliberately absent.
    pub fn waypoint_scan_entries(&self) -> impl Iterator<Item = (UnitRef, i64, i64)> + '_ {
        let a_block_end = self.a_waypoint_count.min(10);
        let j_block_start = 90usize;
        let j_block_end = j_block_start + self.j_waypoint_count.min(10);
        (0..a_block_end).chain(j_block_start..j_block_end).filter_map(move |entry_index| {
            if self.occupied[entry_index] {
                let (x, z) = self.positions[entry_index];
                Some((UnitRef(entry_index as u32), x, z))
            } else {
                None
            }
        })
    }

    /// Oracle mission-object reindex scan without cadence gating. Object
    /// entries are write-only copies in descending fixed-slot order; this
    /// routine does not clear entries whose objects later become inactive.
    /// Mission reset returns the whole table to zero through `reset`.
    pub fn reindex_objects(&mut self, objects: &[ObjectPositionSample]) {
        let mut ordered: Vec<&ObjectPositionSample> = objects
            .iter()
            .filter(|sample| sample.slot < OBJECT_TABLE_SLOTS && sample.flags & 1 != 0)
            .collect();
        ordered.sort_by(|left, right| right.slot.cmp(&left.slot));
        for sample in ordered {
            let index = OBJECT_POSITION_BASE + sample.group.0;
            if index < POSITION_TABLE_ENTRIES as u32 {
                let table_index = index as usize;
                self.positions[table_index] = (sample.x, sample.z);
                self.occupied[table_index] = true;
            }
        }
    }

    /// Reindex object positions on the oracle's 32-tick branch. In a host
    /// integration this call belongs immediately after trigger evaluation;
    /// the method's name preserves that ordering requirement at the API
    /// boundary. Returns false on non-cadence ticks without touching entries.
    pub fn reindex_objects_after_trigger(
        &mut self,
        tick: i64,
        objects: &[ObjectPositionSample],
    ) -> bool {
        if !trigger_evaluation_due(tick) {
            return false;
        }
        self.reindex_objects(objects);
        true
    }
}

/// Sticky `(mover_group, position_designator)` WAYP bitmap backing.
/// Bit packing matches the oracle index `(mover << 8) | designator`.
#[derive(Debug, Clone)]
pub struct WaypointLatchBitmap {
    bits: [u64; POSITION_TABLE_ENTRIES],
}

impl Default for WaypointLatchBitmap {
    fn default() -> Self {
        Self::new()
    }
}

impl WaypointLatchBitmap {
    pub fn new() -> Self {
        WaypointLatchBitmap { bits: [0; POSITION_TABLE_ENTRIES] }
    }

    pub fn reset(&mut self) {
        self.bits = [0; POSITION_TABLE_ENTRIES];
    }

    fn bit_index(unit: UnitRef, designator: UnitRef) -> Option<usize> {
        if unit.0 >= 64 || designator.0 >= POSITION_TABLE_ENTRIES as u32 {
            return None;
        }
        Some(unit.0 as usize * 256 + designator.0 as usize)
    }

    pub fn set(&mut self, unit: UnitRef, designator: UnitRef) {
        if let Some(bit) = Self::bit_index(unit, designator) {
            self.bits[bit / 64] |= 1u64 << (bit % 64);
        }
    }

    pub fn get(&self, unit: UnitRef, designator: UnitRef) -> bool {
        Self::bit_index(unit, designator)
            .is_some_and(|bit| self.bits[bit / 64] & (1u64 << (bit % 64)) != 0)
    }

    /// Run the oracle WAYP scan for already filtered moving objects.
    ///
    /// `movers` is `(mover group, x, z)` in object-position units. The scan
    /// runs only at effective `(tick & 0x37) == 0` - ticks 0 and 8 in every
    /// 64-tick period - and tests only the occupied A/J entries supplied by
    /// [`OraclePositionTable::waypoint_scan_entries`]. Accepted hits are
    /// sticky OR writes and are never cleared here. Returns whether the
    /// cadence permitted a scan, independent of whether any bit changed.
    pub fn scan(
        &mut self,
        tick: i64,
        movers: &[(UnitRef, i64, i64)],
        positions: &OraclePositionTable,
    ) -> bool {
        if tick & 55 != 0 {
            return false;
        }
        let entries: Vec<(UnitRef, i64, i64)> = positions.waypoint_scan_entries().collect();
        for &(mover_group, mover_x, mover_z) in movers {
            for &(designator, waypoint_x, waypoint_z) in &entries {
                if oracle_ground_distance(mover_x - waypoint_x, mover_z - waypoint_z) <= WAYPOINT_CAPTURE_RANGE {
                    self.set(mover_group, designator);
                }
            }
        }
        true
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingSound {
    asset: SoundName,
    action_index: usize,
    fire_at: i64,
}

/// Per-rule runtime state for SQUA cooldowns and sound scheduling. Oracle
/// edge bytes live in the runtime's shared 128-entry ordinal table; sound
/// actions have their own latch bits so a sound deferred by the shared voice
/// retries without re-firing non-sound actions from the same edge.
struct RuleState {
    cooldown_until: i64,
    pending: Vec<PendingSound>,
    sound_latched: Vec<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TerminalLatch {
    Win,
    Lose,
}

/// The trigger runtime: compiled rules plus per-rule state.
pub struct TriggerRuntime {
    pub rules: Vec<Rule>,
    states: Vec<RuleState>,
    /// Oracle edge-byte table. THEN terminators carry the rule ordinal in
    /// their low seven bits, so ordinals alias modulo 128 exactly as the
    /// oracle DAT_00461d08 byte array does.
    edge_fired: [bool; 128],
    /// Interpreter-tail current-target validation cache (`DAT_00460b24`).
    /// It is refreshed after trigger evaluation on 128-tick boundaries, so
    /// predicates during that evaluation compare against the previous
    /// boundary's value. Oracle BSS initialization is zero and mission reset
    /// deliberately does not clear this dword.
    target_slot_cache: i64,
    /// First terminal result latch. Oracle WIN and LOSE are mutually
    /// exclusive: whichever latch is written first suppresses the other.
    terminal_latch: Option<TerminalLatch>,
    /// End tick of the logical trigger-audio voice. At emission the runtime
    /// writes the deterministic serialization deadline derived from the
    /// mission-build duration table; hosts with a real channel can still
    /// override it afterward through `trigger_sound_started` (wall-clock
    /// start) or `set_trigger_voice_active` (mixer scan).
    trigger_voice_busy_until: i64,
    /// Decoded sample durations in fixed 60 Hz sim ticks for every PLAY
    /// asset in the compiled rules, measured once at mission build. The
    /// table is static mission data, so it never participates in state
    /// hashing. Hosts without any audio output (dedicated servers) rely on
    /// it entirely: the emission-time deadline is the only voice-clock
    /// write their channel ever sees.
    sound_durations: std::collections::HashMap<[u8; 12], i64>,
    /// Host-reported channel activity, analogous to the oracle's mixer-voice
    /// scan. Duration is a fallback for hosts that do not report completion.
    trigger_voice_host_active: bool,
    /// Global PEND serialization deadline (`DAT_00460b20` analogue). It is a
    /// deadline, not ownership of the first pending sound: once the deadline
    /// has passed another rule may schedule even if an earlier false-gated
    /// rule never reached its fire phase.
    pend_channel_deadline: i64,
    /// Logical countdown deadlines for the fifteen oracle HUD flash slots.
    /// FLAS scans all slots before firing; any positive countdown makes the
    /// action drop without consuming its edge, so it retries after expiry.
    flash_busy_until: [i64; 15],
}

impl TriggerRuntime {
    pub fn new(rules: Vec<Rule>) -> Self {
        let states = rules
            .iter()
            .map(|rule| RuleState {
                cooldown_until: 0,
                pending: Vec::new(),
                sound_latched: vec![false; rule.actions.len()],
            })
            .collect();
        TriggerRuntime {
            rules,
            states,
            edge_fired: [false; 128],
            target_slot_cache: 0,
            terminal_latch: None,
            trigger_voice_busy_until: 0,
            sound_durations: std::collections::HashMap::new(),
            trigger_voice_host_active: false,
            pend_channel_deadline: 0,
            flash_busy_until: [0; 15],
        }
    }

    /// Install the mission-build sound duration table used for the
    /// deterministic emission-time voice deadline.
    pub fn install_sound_durations(&mut self, durations: std::collections::HashMap<[u8; 12], i64>) {
        self.sound_durations = durations;
    }

    /// Write the deterministic serialization deadline at sound emission.
    /// The oracle's busy channel outlasts the sample by the
    /// cadence-quantized mixer scan, which the doubled sample length
    /// reproduces without any wall-clock input. Hosts with a real mixer
    /// overwrite this through `trigger_sound_started` using the same 2x
    /// measure from the same decode, so the write is identical wherever
    /// it happens. Assets with no decodable duration leave the channel
    /// free - the same end state a host reaches through
    /// `trigger_sound_unplayed`.
    fn mark_voice_busy(
        sound_durations: &std::collections::HashMap<[u8; 12], i64>,
        busy_until: &mut i64,
        asset: &crate::trigger::SoundName,
        current_tick: i64,
    ) {
        if let Some(duration) = sound_durations.get(&asset.0) {
            *busy_until = current_tick.saturating_add(duration.saturating_mul(2).max(1));
        }
    }

    /// Evaluate only on the oracle's 32-mission-tick interpreter cadence.
    /// Returns `None` without touching rule state on other ticks. Hosts using
    /// oracle position backing must perform `reindex_objects_after_trigger`
    /// immediately after a `Some` result rather than before evaluation.
    pub fn evaluate_on_oracle_cadence(&mut self, world: &dyn WorldState) -> Option<Vec<Effect>> {
        if !trigger_evaluation_due(world.mission_tick()) {
            return None;
        }
        Some(self.evaluate(world))
    }

    /// Record that the host actually started a trigger sound. Duration is
    /// wall-clock audio converted to fixed 60 Hz sim ticks; evaluations only
    /// occur on the oracle's 32-tick cadence, so sub-tick output latency is
    /// conservatively absorbed by that cadence.
    pub fn trigger_sound_started(&mut self, duration_ticks: i64, start_tick: i64) {
        self.trigger_voice_busy_until = start_tick.saturating_add(duration_ticks.max(1));
    }

    /// Report voice activity from the decoded duration on hosts without a mixer.
    pub fn trigger_voice_active_by_duration(&self, tick: i64) -> bool {
        tick < self.trigger_voice_busy_until
    }

    /// Clear the provisional voice allocation when a trigger sound could not
    /// be decoded or played at all.
    pub fn trigger_sound_unplayed(&mut self) {
        self.trigger_voice_busy_until = 0;
        self.trigger_voice_host_active = false;
    }

    /// Report real trigger-channel activity from the audio host. This is the
    /// closest host analogue of the oracle's active-mixer-voice scan: an
    /// inactive report retires the duration fallback immediately, while an
    /// active report keeps the voice busy even if the fixed-tick estimate was
    /// too short.
    pub fn set_trigger_voice_active(&mut self, active: bool) {
        self.trigger_voice_host_active = active;
        if !active {
            self.trigger_voice_busy_until = 0;
        }
    }

    /// Mark the host mixer scan as unknown without retiring the decoded
    /// duration fallback. Accelerated/headless hosts use this when their
    /// wall-clock channel state cannot be interpreted on the fixed 60 Hz
    /// mission-clock domain; interactive hosts should use the authoritative
    /// boolean scan above instead.
    pub fn clear_trigger_voice_host_report(&mut self) {
        self.trigger_voice_host_active = false;
    }

    /// Read-only oracle edge-byte table for semantic state export. This exposes
    /// the mutable latch bytes without permitting callers to mutate rule state.
    pub fn edge_fired_bytes(&self) -> [u8; 128] {
        let mut out = [0u8; 128];
        for (edge_index, fired) in self.edge_fired.iter().enumerate() {
            out[edge_index] = u8::from(*fired);
        }
        out
    }

    pub fn pend_channel_deadline(&self) -> i64 {
        self.pend_channel_deadline
    }

    pub fn target_slot_cache(&self) -> i64 {
        self.target_slot_cache
    }

    pub fn terminal_latch_code(&self) -> i64 {
        match self.terminal_latch {
            Some(TerminalLatch::Win) => 1,
            Some(TerminalLatch::Lose) => 2,
            None => 0,
        }
    }

    pub fn voice_state(&self) -> (i64, bool) {
        (self.trigger_voice_busy_until, self.trigger_voice_host_active)
    }

    pub fn flash_busy_until(&self) -> [i64; 15] {
        self.flash_busy_until
    }

    /// Stable digest of dynamic trigger state for replay validation. Static
    /// rule bytecode is excluded; this captures only mutable latches,
    /// cooldowns, sound deferrals, voice ownership, PEND ownership, and HUD
    /// flash countdowns.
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
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        mix_u64(&mut hash, self.states.len() as u64);
        for fired in self.edge_fired {
            mix(&mut hash, u8::from(fired));
        }
        for state in &self.states {
            mix_u64(&mut hash, state.cooldown_until as u64);
            mix_u64(&mut hash, state.pending.len() as u64);
            for pending in &state.pending {
                for byte in pending.asset.0 {
                    mix(&mut hash, byte);
                }
                mix_u64(&mut hash, pending.action_index as u64);
                mix_u64(&mut hash, pending.fire_at as u64);
            }
            for latched in &state.sound_latched {
                mix(&mut hash, u8::from(*latched));
            }
        }
        mix_u64(&mut hash, self.target_slot_cache as u64);
        match self.terminal_latch {
            Some(TerminalLatch::Win) => mix(&mut hash, 1),
            Some(TerminalLatch::Lose) => mix(&mut hash, 2),
            None => mix(&mut hash, 0),
        }
        mix_u64(&mut hash, self.trigger_voice_busy_until as u64);
        mix(&mut hash, u8::from(self.trigger_voice_host_active));
        mix_u64(&mut hash, self.pend_channel_deadline as u64);
        for deadline in self.flash_busy_until {
            mix_u64(&mut hash, deadline as u64);
        }
        hash
    }

    fn validated_target_class_state(world: &dyn WorldState, target_slot_cache: i64, air: bool) -> bool {
        let slot = world.target_object_slot();
        if slot < 0 || (world.mission_tick() & 127) != 0 || slot != target_slot_cache {
            return false;
        }
        let flags = world.target_object_flags();
        if flags & (1 << 0) == 0 || flags & (1 << 5) == 0 || flags & (1 << 6) != 0 {
            return false;
        }
        (flags & (1 << 4) != 0) == air
    }

    /// Oracle FACE/NOTF effective operand. The handlers (004641b1/004641fc)
    /// read their designator byte at record+5 - one byte past the emitted
    /// operand - so the byte they consume is whatever follows the record in
    /// the stream: the next connective's opcode, or the rule terminator
    /// (0x80 | ordinal) when the verb is the last condition. The compiled
    /// operand itself is never consulted.
    fn face_operand(ordinal: usize, following_connective: Option<Connective>) -> UnitRef {
        UnitRef(match following_connective {
            Some(connective) => connective.opcode(),
            None => (1 << 7) | (ordinal as u32 & 127),
        })
    }

    fn eval_condition(
        verb: &Verb,
        world: &dyn WorldState,
        target_slot_cache: i64,
        ordinal: usize,
        following_connective: Option<Connective>,
    ) -> bool {
        match verb {
            // Oracle comparisons are inverted from the original prototype:
            // TIME becomes true only after its deadline; COUN after the
            // counter has elapsed at least the requested interval.
            Verb::Time { ticks } => *ticks < world.mission_tick(),
            Verb::Count { ticks } => world.counter_elapsed() >= *ticks,
            Verb::Near { dist, unit } => world.distance_to(*unit) <= *dist,
            Verb::Far { dist, unit } => world.distance_to(*unit) >= *dist,
            Verb::Above { alt } => world.player_altitude() >= *alt,
            Verb::Below { alt } => world.player_altitude() <= *alt,
            Verb::Speed { speed } => world.object_speed() >= *speed,
            Verb::Kill { unit, count } => world.unit_kill_count(*unit) >= *count,
            Verb::Elim { unit } => world.group_eliminated(*unit),
            Verb::Alive { unit } => {
                let population = world.unit_initial_population(*unit);
                if population >= 0 {
                    world.unit_kill_count(*unit) < population
                } else {
                    world.unit_alive(*unit)
                }
            }
            // INTA is exactly kill_count == 0. It deliberately does not
            // require a nonzero initial population.
            Verb::Intact { unit } => world.unit_kill_count(*unit) == 0,
            Verb::Destroyed { unit } => {
                let population = world.unit_initial_population(*unit);
                if population >= 0 {
                    population != 0 && population <= world.unit_kill_count(*unit)
                } else {
                    world.unit_destroyed(*unit)
                }
            }
            Verb::Attack { unit } => world.unit_attacked(*unit),
            Verb::Sees { unit } => world.unit_acquired(*unit),
            Verb::Enco { a, b } => world.visibility(*a, *b),
            Verb::Waypoint { unit, target } => world.waypoint_reached(*unit, *target),
            Verb::Face { .. } => world.facing(Self::face_operand(ordinal, following_connective)),
            Verb::NotFace { .. } => !world.facing(Self::face_operand(ordinal, following_connective)),
            Verb::TargetAir => Self::validated_target_class_state(world, target_slot_cache, true),
            Verb::TargetGround => Self::validated_target_class_state(world, target_slot_cache, false),
            Verb::GearDeployed => world.gear_value() >= 1 << 30,
            Verb::RocketsLe { n } => world.has_rocket_capability() && world.ammo_rockets() <= *n,
            Verb::HellfireLe { n } => world.has_hellfire_capability() && world.ammo_hellfire() <= *n,
            Verb::StingerLe { n } => world.has_stinger_capability() && world.ammo_stinger() <= *n,
            Verb::ArtilleryLe { n } => world.artillery_rounds() <= *n,
            Verb::WeaponState { n } => (world.weapon_state() & 7) == *n,
            Verb::DamageLe { n } => world.player_hull_unscaled() <= *n,
            Verb::WingmanEvent { id } => world.consume_wingman_event(*id),
            _ => false, // actions are never evaluated as conditions
        }
    }

    fn effect_of(verb: &Verb) -> Option<Effect> {
        match verb {
            // WIN/LOSE are level-sensitive terminal latches handled directly
            // by evaluation rather than by the edge-gated effect path.
            Verb::End => Some(Effect::End),
            Verb::Text { id } => Some(Effect::Text { id: *id }),
            Verb::Elim { unit } => Some(Effect::Kill { unit: *unit }),
            Verb::Vaporize { unit } => Some(Effect::Vaporize { unit: *unit }),
            Verb::Route { unit, route } => Some(Effect::Route { unit: *unit, route: *route }),
            Verb::SetAi { unit, ai } => Some(Effect::SetAi { unit: *unit, ai: *ai }),
            Verb::ClearCounter => Some(Effect::ClearCounter),
            Verb::Alert { level } => Some(Effect::Alert { level: *level }),
            Verb::Flash { slot, duration_ticks } => Some(Effect::FlashHud {
                slot: *slot,
                duration_ticks: *duration_ticks,
            }),
            _ => None,
        }
    }

    /// Evaluate all rules once, returning effects to apply. Oracle edge bytes
    /// are once-only: they are written when an edge-gated action fires and are
    /// never re-armed by a false condition. PLAY/FLAS busy drops happen before
    /// their edge-byte write and therefore retry; PEND similarly does not
    /// consume the edge during its scheduling phase. SQUA repeats on cooldown
    /// while true and does not consume its cooldown against a busy voice.
    pub fn evaluate(&mut self, world: &dyn WorldState) -> Vec<Effect> {
        let current_tick = world.mission_tick();
        let validation_cache = self.target_slot_cache;
        let mut effects = Vec::new();
        for (rule_index, rule) in self.rules.iter().enumerate() {
            if rule.conditions.is_empty() {
                continue;
            }
            let ordinal = rule_index & 127;
            let mut combined = Self::eval_condition(
                &rule.conditions[0].1,
                world,
                validation_cache,
                ordinal,
                rule.conditions.get(1).map(|(connective, _)| *connective),
            );
            for (condition_index, (connective, verb)) in rule.conditions.iter().enumerate().skip(1) {
                let next_value = Self::eval_condition(
                    verb,
                    world,
                    validation_cache,
                    ordinal,
                    rule.conditions.get(condition_index + 1).map(|(next_connective, _)| *next_connective),
                );
                combined = connective.apply(combined, next_value);
            }
            let state = &mut self.states[rule_index];
            if !combined {
                // The oracle never clears the edge byte, sound deferral state,
                // PEND rule slot, or SQUA cooldown on this path. Action
                // handlers themselves gate on AH, so false rules simply do no
                // work this evaluation.
                continue;
            }

            // Service already armed PEND timers before considering new edges.
            // Even a zero-delay PEND therefore fires no earlier than the next
            // interpreter evaluation, matching the two-phase oracle action.
            let mut pend_fired = false;
            if !self.edge_fired[ordinal] {
                let mut remaining = Vec::with_capacity(state.pending.len());
                for pending in state.pending.drain(..) {
                    if current_tick >= pending.fire_at {
                        if current_tick < self.trigger_voice_busy_until || self.trigger_voice_host_active {
                            // Busy scan before firing: keep the expired timer so
                            // the evaluation retries after the voice becomes free.
                            remaining.push(pending);
                        } else {
                            Self::mark_voice_busy(&self.sound_durations, &mut self.trigger_voice_busy_until, &pending.asset, current_tick);
                            effects.push(Effect::PlaySound { asset: pending.asset, trigger: true });
                            pend_fired = true;
                        }
                    } else {
                        remaining.push(pending);
                    }
                }
                state.pending = remaining;
            }
            if pend_fired {
                // PEND consumes the rule edge only in its fire phase.
                self.edge_fired[ordinal] = true;
            }

            // Edge-gated actions in one textual action list belong to the
            // same rule evaluation. Snapshot the oracle edge byte after PEND's
            // fire phase but before dispatching the list: a write by the first
            // action must not suppress sibling actions on this evaluation.
            // Individual handlers still choose where they write the byte -
            // after their oracle busy scans for PLAY/FLAS, and only in the
            // fire phase for PEND - so a busy leading sound/flash can still be
            // permanently lost when a sibling action consumes the shared byte.
            let edge_open_for_actions = !self.edge_fired[ordinal];
            for (action_index, action) in rule.actions.iter().enumerate() {
                match action {
                    Verb::Flash { slot, duration_ticks } => {
                        if edge_open_for_actions {
                            // Oracle FLAS scans slots 14 down to 0 before
                            // writing the rule edge byte. A busy slot drops
                            // the flash without consuming the edge; when the
                            // scan is clear even an out-of-range slot consumes
                            // the edge but writes no countdown.
                            let any_flash_busy = self
                                .flash_busy_until
                                .iter()
                                .rev()
                                .any(|&deadline| current_tick < deadline);
                            if !any_flash_busy {
                                self.edge_fired[ordinal] = true;
                                if (0..15).contains(slot) {
                                    let slot_index = *slot as usize;
                                    self.flash_busy_until[slot_index] = current_tick + (*duration_ticks).max(0);
                                    effects.push(Effect::FlashHud {
                                        slot: *slot,
                                        duration_ticks: *duration_ticks,
                                    });
                                }
                            }
                        }
                    }
                    Verb::Pend { delay_ticks, asset } => {
                        if edge_open_for_actions && !state.sound_latched[action_index] {
                            if current_tick < self.trigger_voice_busy_until
                                || self.trigger_voice_host_active
                                || current_tick < self.pend_channel_deadline
                            {
                                // Busy/global-PEND scan before arming: the
                                // scheduling latch stays open and retries later.
                            } else {
                                let fire_tick = current_tick + delay_ticks;
                                state.pending.push(PendingSound {
                                    asset: *asset,
                                    action_index,
                                    fire_at: fire_tick,
                                });
                                self.pend_channel_deadline = fire_tick;
                                state.sound_latched[action_index] = true;
                            }
                        }
                    }
                    Verb::Play { asset } => {
                        if edge_open_for_actions && !state.sound_latched[action_index] {
                            if current_tick < self.trigger_voice_busy_until || self.trigger_voice_host_active {
                                // Oracle PLAY drops before writing the edge
                                // byte when the active-sound scan is busy, so
                                // a single-action PLAY rule retries later.
                            } else {
                                Self::mark_voice_busy(&self.sound_durations, &mut self.trigger_voice_busy_until, asset, current_tick);
                                effects.push(Effect::PlaySound { asset: *asset, trigger: true });
                                state.sound_latched[action_index] = true;
                                // The edge byte is written before the oracle's
                                // audio-enable gates. A later host decode
                                // failure therefore does not re-arm PLAY.
                                self.edge_fired[ordinal] = true;
                            }
                        }
                    }
                    Verb::Squa { .. } => {}
                    Verb::Win => {
                        if self.terminal_latch.is_none() {
                            self.terminal_latch = Some(TerminalLatch::Win);
                            effects.push(Effect::Win);
                        }
                    }
                    Verb::Lose => {
                        if self.terminal_latch.is_none() {
                            self.terminal_latch = Some(TerminalLatch::Lose);
                            effects.push(Effect::Lose);
                        }
                    }
                    _ => {
                        if edge_open_for_actions {
                            self.edge_fired[ordinal] = true;
                            if let Some(effect) = Self::effect_of(action) {
                                effects.push(effect);
                            }
                        }
                    }
                }
            }

            // SQUA exception: repeats on cooldown while the condition holds.
            // The busy scan runs before cooldown rearm, so a deferred firing
            // retries on a later interpreter evaluation instead of being lost.
            for action in &rule.actions {
                if let Verb::Squa { cooldown_ticks, asset } = action {
                    if current_tick >= state.cooldown_until
                        && current_tick >= self.trigger_voice_busy_until
                        && !self.trigger_voice_host_active
                    {
                        state.cooldown_until = current_tick + cooldown_ticks;
                        Self::mark_voice_busy(&self.sound_durations, &mut self.trigger_voice_busy_until, asset, current_tick);
                        effects.push(Effect::PlaySound { asset: *asset, trigger: true });
                    }
                }
            }
        }

        // The interpreter tail refreshes its current-target validation cache
        // after trigger evaluation on 128-tick boundaries. Predicates above
        // deliberately used the previous boundary's cached value.
        if (current_tick & 127) == 0 {
            self.target_slot_cache = world.target_object_slot();
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trigger::compile_section;

    struct TestWorld {
        tick: i64,
    }

    impl WorldState for TestWorld {
        fn mission_tick(&self) -> i64 { self.tick }
        fn counter_elapsed(&self) -> i64 { self.tick }
        fn unit_alive(&self, _: UnitRef) -> bool { true }
        fn unit_intact(&self, _: UnitRef) -> bool { true }
        fn unit_destroyed(&self, _: UnitRef) -> bool { false }
        fn group_eliminated(&self, _: UnitRef) -> bool { false }
        fn distance_to(&self, _: UnitRef) -> i64 { i64::MAX }
        fn player_altitude(&self) -> i64 { 0 }
        fn object_speed(&self) -> i64 { 0 }
        fn visibility(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn waypoint_reached(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn facing(&self, _: UnitRef) -> bool { false }
        fn gear_value(&self) -> i64 { 0 }
        fn ammo_rockets(&self) -> i64 { 99 }
        fn ammo_hellfire(&self) -> i64 { 8 }
        fn ammo_stinger(&self) -> i64 { 0 }
        fn player_hull(&self) -> i64 { 500 }
        fn weapon_state(&self) -> i64 { 1 }
    }

    fn compile(script: &[&str]) -> TriggerRuntime {
        let owned: Vec<String> = script.iter().map(|text| text.to_string()).collect();
        let rules = compile_section(&owned).unwrap();
        let mut runtime = TriggerRuntime::new(rules);
        // Mirror the production mission-build bake: every sound asset gets
        // a nominal decodable duration so emission busies the voice channel.
        // Tests driving host callbacks overwrite these deadlines exactly as
        // interactive hosts do.
        let mut durations = std::collections::HashMap::new();
        for rule in &runtime.rules {
            for action in &rule.actions {
                match action {
                    Verb::Play { asset } | Verb::Squa { asset, .. } | Verb::Pend { asset, .. } => {
                        durations.insert(asset.0, 8);
                    }
                    _ => {}
                }
            }
        }
        runtime.install_sound_durations(durations);
        runtime
    }

    #[test]
    fn oracle_cadence_helper_gates_evaluation_without_touching_offticks() {
        let mut runtime = compile(&["if", "inta, a", "then", "text, 1"]);
        assert!(runtime.evaluate_on_oracle_cadence(&TestWorld { tick: 1 }).is_none());
        assert_eq!(
            runtime.evaluate_on_oracle_cadence(&TestWorld { tick: 32 }),
            Some(vec![Effect::Text { id: 1 }])
        );
    }

    #[test]
    fn position_table_is_zero_filled_and_lower_object_slot_wins() {
        let mut table = OraclePositionTable::new();
        let entry = UnitRef(OBJECT_POSITION_BASE + 2);
        assert_eq!(table.position(entry), (0, 0), "unpopulated entries read as zero");
        let samples = [
            ObjectPositionSample { slot: 9, group: UnitRef(2), x: 100, z: 100, flags: 1 },
            ObjectPositionSample { slot: 2, group: UnitRef(2), x: 200, z: 220, flags: 1 },
        ];
        assert!(table.reindex_objects_after_trigger(32, &samples));
        assert_eq!(table.position(entry), (200, 220), "downward scan leaves the lower slot last");

        let moved = [ObjectPositionSample { slot: 2, group: UnitRef(2), x: 300, z: 330, flags: 1 }];
        assert!(!table.reindex_objects_after_trigger(33, &moved), "off-cadence ticks do not reindex");
        assert_eq!(table.position(entry), (200, 220));
    }

    #[test]
    fn inactive_objects_do_not_participate_in_reindex() {
        let mut table = OraclePositionTable::new();
        let samples = [
            ObjectPositionSample { slot: 1, group: UnitRef(3), x: 100, z: 100, flags: 0 },
            ObjectPositionSample { slot: 2, group: UnitRef(3), x: 200, z: 200, flags: 1 },
        ];
        table.reindex_objects(&samples);
        assert_eq!(table.position(UnitRef(OBJECT_POSITION_BASE + 3)), (200, 200));
    }

    #[test]
    fn waypoint_scan_domain_contains_only_occupied_a_and_j_entries() {
        let mut table = OraclePositionTable::new();
        table.install_player_waypoints(&[(1, 2), (3, 4)]);
        assert!(table.install_npc_waypoints(b'b', &[(5, 6)]));
        assert!(table.install_npc_waypoints(b'j', &[(7, 8)]));
        let entries: Vec<u32> = table
            .waypoint_scan_entries()
            .map(|(designator, _, _)| designator.0)
            .collect();
        assert_eq!(entries, vec![0, 1, 90], "B-block entries are outside the oracle scan");
    }

    #[test]
    fn waypoint_scan_cadence_and_sticky_latches_are_oracle_shaped() {
        let mut table = OraclePositionTable::new();
        table.install_player_waypoints(&[(0, 0)]);
        table.install_npc_waypoints(b'b', &[(0, 0)]);
        table.install_npc_waypoints(b'j', &[(0, 0)]);
        let mover = UnitRef(15);
        let movers = [(mover, 0, 0)];
        let mut latches = WaypointLatchBitmap::new();

        assert!(!latches.scan(1, &movers, &table));
        assert!(!latches.get(mover, UnitRef(0)));
        assert!(latches.scan(0, &movers, &table));
        assert!(latches.get(mover, UnitRef(0)), "A block latched");
        assert!(latches.get(mover, UnitRef(90)), "J block latched");
        assert!(!latches.get(mover, UnitRef(10)), "B block never scans");
        for tick in [2, 16, 32, 48] {
            assert!(!latches.scan(tick, &[], &table), "tick {tick} is outside the WAYP cadence");
        }
        for tick in [8, 64, 72] {
            assert!(latches.scan(tick, &[], &table), "tick {tick} is inside the WAYP cadence");
        }
    }

    #[test]
    fn script_waypoint_positions_use_signed_dword_shift_bits() {
        let (x, z) = script_waypoint_position(5824, 3490);
        assert_eq!(x, i64::from(5824i32.wrapping_shl(19)));
        assert_eq!(z, i64::from(3490i32.wrapping_shl(19)));
    }

    #[test]
    fn group_destruction_plan_orders_slots_and_draws_only_for_live_elim_members() {
        let mut rng = 0x5ce4_dead;
        let mut expected_rng = rng;
        let first = crate::ai::advance_oracle_rng(&mut expected_rng);
        let second = crate::ai::advance_oracle_rng(&mut expected_rng);
        let plan = Effect::Kill { unit: UnitRef(2) }.group_destruction_plan(
            [(9, true), (2, true), (5, false), (0x800, true)],
            &mut rng,
        );
        assert_eq!(rng, expected_rng, "one draw per positive-hull member in scan order");
        assert_eq!(
            plan,
            vec![
                DestructionCountdown { object_slot: 2, countdown: (first & 0xff) + 1 },
                DestructionCountdown { object_slot: 9, countdown: (second & 0xff) + 1 },
            ]
        );

        let mut rng = 0x5ce4_dead;
        let plan = Effect::Vaporize { unit: UnitRef(2) }.group_destruction_plan(
            [(9, true), (2, true), (5, false)],
            &mut rng,
        );
        assert_eq!(rng, 0x5ce4_dead, "VAPO consumes no RNG draws");
        assert_eq!(
            plan,
            vec![
                DestructionCountdown { object_slot: 2, countdown: 1 },
                DestructionCountdown { object_slot: 9, countdown: 1 },
            ]
        );
    }

    struct PredicateWorld {
        distance: i64,
        altitude: i64,
        speed: i64,
        hull: i64,
        weapon: i64,
        kill_count: i64,
    }

    impl Default for PredicateWorld {
        fn default() -> Self {
            PredicateWorld { distance: i64::MAX, altitude: 0, speed: 0, hull: 500, weapon: 1, kill_count: 0 }
        }
    }

    impl WorldState for PredicateWorld {
        fn mission_tick(&self) -> i64 { 0 }
        fn counter_elapsed(&self) -> i64 { 0 }
        fn unit_alive(&self, _: UnitRef) -> bool { false }
        fn unit_intact(&self, _: UnitRef) -> bool { false }
        fn unit_destroyed(&self, _: UnitRef) -> bool { false }
        fn group_eliminated(&self, _: UnitRef) -> bool { false }
        fn unit_kill_count(&self, _: UnitRef) -> i64 { self.kill_count }
        fn distance_to(&self, _: UnitRef) -> i64 { self.distance }
        fn player_altitude(&self) -> i64 { self.altitude }
        fn object_speed(&self) -> i64 { self.speed }
        fn visibility(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn waypoint_reached(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn facing(&self, _: UnitRef) -> bool { false }
        fn gear_value(&self) -> i64 { 0 }
        fn ammo_rockets(&self) -> i64 { 0 }
        fn ammo_hellfire(&self) -> i64 { 0 }
        fn ammo_stinger(&self) -> i64 { 0 }
        fn player_hull(&self) -> i64 { self.hull }
        fn weapon_state(&self) -> i64 { self.weapon }
    }

    struct OracleWorld {
        tick: i64,
        attacked: bool,
        acquired: bool,
        artillery: i64,
        wingman: std::cell::RefCell<i64>,
        rocket_ammo: i64,
        hellfire_ammo: i64,
        stinger_ammo: i64,
        rocket_capability: bool,
        hellfire_capability: bool,
        stinger_capability: bool,
        object_slot: i64,
        object_flags: u32,
        speed: i64,
        gear: i64,
        hull_unscaled: i64,
        population: i64,
        kill_count: i64,
    }

    impl Default for OracleWorld {
        fn default() -> Self {
            OracleWorld {
                tick: 0,
                attacked: false,
                acquired: false,
                artillery: 0,
                wingman: std::cell::RefCell::new(0),
                rocket_ammo: 0,
                hellfire_ammo: 0,
                stinger_ammo: 0,
                rocket_capability: true,
                hellfire_capability: true,
                stinger_capability: true,
                object_slot: 3,
                object_flags: 0x31,
                speed: 0,
                gear: 0,
                hull_unscaled: 500,
                population: -1,
                kill_count: 0,
            }
        }
    }

    impl WorldState for OracleWorld {
        fn mission_tick(&self) -> i64 { self.tick }
        fn counter_elapsed(&self) -> i64 { self.tick }
        fn unit_alive(&self, _: UnitRef) -> bool { false }
        fn unit_intact(&self, _: UnitRef) -> bool { false }
        fn unit_destroyed(&self, _: UnitRef) -> bool { false }
        fn unit_kill_count(&self, _: UnitRef) -> i64 { self.kill_count }
        fn unit_initial_population(&self, _: UnitRef) -> i64 { self.population }
        fn unit_attacked(&self, _: UnitRef) -> bool { self.attacked }
        fn unit_acquired(&self, _: UnitRef) -> bool { self.acquired }
        fn group_eliminated(&self, _: UnitRef) -> bool { false }
        fn distance_to(&self, _: UnitRef) -> i64 { i64::MAX }
        fn player_altitude(&self) -> i64 { 0 }
        fn object_speed(&self) -> i64 { self.speed }
        fn visibility(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn waypoint_reached(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn facing(&self, _: UnitRef) -> bool { false }
        fn target_object_slot(&self) -> i64 { self.object_slot }
        fn target_object_flags(&self) -> u32 { self.object_flags }
        fn gear_value(&self) -> i64 { self.gear }
        fn ammo_rockets(&self) -> i64 { self.rocket_ammo }
        fn ammo_hellfire(&self) -> i64 { self.hellfire_ammo }
        fn ammo_stinger(&self) -> i64 { self.stinger_ammo }
        fn has_rocket_capability(&self) -> bool { self.rocket_capability }
        fn has_hellfire_capability(&self) -> bool { self.hellfire_capability }
        fn has_stinger_capability(&self) -> bool { self.stinger_capability }
        fn artillery_rounds(&self) -> i64 { self.artillery }
        fn consume_wingman_event(&self, id: i64) -> bool {
            let mut mailbox = self.wingman.borrow_mut();
            if *mailbox == id {
                *mailbox = 0;
                true
            } else {
                false
            }
        }
        fn player_hull(&self) -> i64 { 500 }
        fn player_hull_unscaled(&self) -> i64 { self.hull_unscaled }
        fn weapon_state(&self) -> i64 { 1 }
    }

    #[test]
    fn near_and_far_comparisons_are_inclusive() {
        let boundary = 800 * crate::trigger::DIST_UNIT;
        let mut near = compile(&["if", "nearer, 800, A1", "then", "text, 1"]);
        let world = PredicateWorld { distance: boundary, ..PredicateWorld::default() };
        assert_eq!(near.evaluate(&world), vec![Effect::Text { id: 1 }]);

        let mut far = compile(&["if", "farther, 800, A1", "then", "text, 2"]);
        assert_eq!(far.evaluate(&world), vec![Effect::Text { id: 2 }]);
    }

    #[test]
    fn altitude_and_speed_comparisons_are_inclusive() {
        let altitude = (5 + 8) * crate::trigger::DIST_UNIT;
        let mut above = compile(&["if", "above, 5", "then", "text, 1"]);
        let world = PredicateWorld { altitude, ..PredicateWorld::default() };
        assert_eq!(above.evaluate(&world), vec![Effect::Text { id: 1 }]);

        let mut below = compile(&["if", "below, 5", "then", "text, 2"]);
        assert_eq!(below.evaluate(&world), vec![Effect::Text { id: 2 }]);

        let speed = 30 * crate::trigger::SPEED_UNIT;
        let mut fast = compile(&["if", "speed, 30", "then", "text, 3"]);
        let world = PredicateWorld { speed, ..PredicateWorld::default() };
        assert_eq!(fast.evaluate(&world), vec![Effect::Text { id: 3 }]);
    }

    #[test]
    fn killed_condition_uses_group_kill_count_inclusively() {
        let mut runtime = compile(&["if", "killed, B, 1", "then", "play, KILLED.wav"]);
        assert!(runtime.evaluate(&PredicateWorld::default()).is_empty());
        let emitted = runtime.evaluate(&PredicateWorld { kill_count: 1, ..PredicateWorld::default() });
        assert_eq!(trigger_sound_names(&emitted), vec!["KILLED.wav"]);
    }

    #[test]
    fn damage_tests_remaining_hull_not_accumulated_damage() {
        let mut runtime = compile(&["if", "damage, 30", "then", "text, 1"]);
        assert!(runtime.evaluate(&PredicateWorld::default()).is_empty(), "full hull is not damage");
        assert_eq!(
            runtime.evaluate(&PredicateWorld { hull: 30, ..PredicateWorld::default() }),
            vec![Effect::Text { id: 1 }],
            "hull at the operand satisfies DAMA"
        );
    }

    #[test]
    fn weapon_tests_low_three_bits_for_equality() {
        let mut runtime = compile(&["if", "weapon, 1", "then", "text, 1"]);
        assert_eq!(runtime.evaluate(&PredicateWorld::default()), vec![Effect::Text { id: 1 }]);

        let mut runtime = compile(&["if", "weapon, 1", "then", "text, 1"]);
        assert!(runtime.evaluate(&PredicateWorld { weapon: 0, ..PredicateWorld::default() }).is_empty());
        assert_eq!(
            runtime.evaluate(&PredicateWorld { weapon: 9, ..PredicateWorld::default() }),
            vec![Effect::Text { id: 1 }],
            "only the low three weapon bits participate"
        );
    }

    #[test]
    fn sees_is_one_operand_and_reads_acquisition_byte() {
        let mut runtime = compile(&["if", "sees, b", "then", "text, 1"]);
        assert!(runtime.evaluate(&OracleWorld::default()).is_empty());
        assert_eq!(
            runtime.evaluate(&OracleWorld { acquired: true, ..OracleWorld::default() }),
            vec![Effect::Text { id: 1 }]
        );
    }

    #[test]
    fn atta_reads_group_damage_event_byte() {
        let mut runtime = compile(&["if", "attacked, b", "then", "text, 1"]);
        assert!(runtime.evaluate(&OracleWorld::default()).is_empty());
        assert_eq!(
            runtime.evaluate(&OracleWorld { attacked: true, ..OracleWorld::default() }),
            vec![Effect::Text { id: 1 }]
        );
    }

    #[test]
    fn artillery_and_gear_predicates_read_oracle_state() {
        let mut runtime = compile(&["if", "artillery, 4", "then", "text, 1"]);
        assert!(runtime.evaluate(&OracleWorld { artillery: 5, ..OracleWorld::default() }).is_empty());
        let mut runtime = compile(&["if", "artillery, 4", "then", "text, 1"]);
        assert_eq!(
            runtime.evaluate(&OracleWorld { artillery: 4, ..OracleWorld::default() }),
            vec![Effect::Text { id: 1 }]
        );

        let mut runtime = compile(&["if", "gear", "then", "text, 2"]);
        assert!(runtime.evaluate(&OracleWorld { gear: 0x3fff_ffff, ..OracleWorld::default() }).is_empty());
        let mut runtime = compile(&["if", "gear", "then", "text, 2"]);
        assert_eq!(
            runtime.evaluate(&OracleWorld { gear: 0x4000_0000, ..OracleWorld::default() }),
            vec![Effect::Text { id: 2 }]
        );
    }

    #[test]
    fn wingman_mailbox_is_consumed_by_first_matching_rule() {
        let mut runtime = compile(&[
            "if", "wingman, 7", "then", "text, 1",
            "if", "wingman, 7", "then", "text, 2",
        ]);
        let world = OracleWorld { wingman: std::cell::RefCell::new(7), ..OracleWorld::default() };
        assert_eq!(runtime.evaluate(&world), vec![Effect::Text { id: 1 }]);
        assert_eq!(*world.wingman.borrow(), 0);
    }

    #[test]
    fn ammunition_predicates_require_capability_gates() {
        for (verb, capable) in [("rocket", true), ("rocket", false)] {
            let mut runtime = compile(&["if", &format!("{verb}, 0"), "then", "text, 1"]);
            let world = OracleWorld { rocket_capability: capable, ..OracleWorld::default() };
            if capable {
                assert_eq!(runtime.evaluate(&world), vec![Effect::Text { id: 1 }]);
            } else {
                assert!(runtime.evaluate(&world).is_empty());
            }
        }

        let mut runtime = compile(&["if", "hellfire, 0", "then", "text, 2"]);
        assert!(runtime.evaluate(&OracleWorld { hellfire_capability: false, ..OracleWorld::default() }).is_empty());
        let mut runtime = compile(&["if", "stinger, 0", "then", "text, 3"]);
        assert!(runtime.evaluate(&OracleWorld { stinger_capability: false, ..OracleWorld::default() }).is_empty());
    }

    #[test]
    fn tair_and_tgnd_require_cached_target_slot_boundary_and_flag_gates() {
        let mut runtime = compile(&["if", "tair", "then", "text, 1"]);
        assert!(runtime.evaluate(&OracleWorld::default()).is_empty(), "target slot 3 does not match the oracle zero-initial cache at tick zero");
        assert!(
            runtime.evaluate(&OracleWorld { tick: 32, ..OracleWorld::default() }).is_empty(),
            "not a 128-tick validation boundary"
        );
        assert_eq!(
            runtime.evaluate(&OracleWorld { tick: 128, ..OracleWorld::default() }),
            vec![Effect::Text { id: 1 }],
            "stable cached airborne object passes on the next 128-tick boundary"
        );

        let mut runtime = compile(&["if", "tair", "then", "text, 1"]);
        runtime.evaluate(&OracleWorld::default());
        assert!(
            runtime.evaluate(&OracleWorld { tick: 128, object_flags: 0x11, ..OracleWorld::default() }).is_empty(),
            "missing shared flag bit 0x20 gates TAIR false"
        );

        let mut runtime = compile(&["if", "tgnd", "then", "text, 2"]);
        runtime.evaluate(&OracleWorld { object_flags: 0x21, ..OracleWorld::default() });
        assert_eq!(
            runtime.evaluate(&OracleWorld { tick: 128, object_flags: 0x21, ..OracleWorld::default() }),
            vec![Effect::Text { id: 2 }]
        );

        let mut runtime = compile(&["if", "tair", "then", "text, 3"]);
        runtime.evaluate(&OracleWorld::default());
        assert!(
            runtime.evaluate(&OracleWorld { tick: 128, object_slot: 4, ..OracleWorld::default() }).is_empty(),
            "current slot must equal the cached validation slot"
        );
    }

    #[test]
    fn tair_and_tgnd_reject_the_no_target_sentinel_even_after_it_is_cached() {
        let mut runtime = TriggerRuntime::new(crate::trigger::compile_embedded_wingman_alert_script().unwrap());
        for tick in [0, 32, 64, 96, 128, 256] {
            let effects = runtime.evaluate(&OracleWorld { tick, object_slot: -1, ..OracleWorld::default() });
            assert!(
                !trigger_sound_names(&effects).iter().any(|name| matches!(name.as_str(), "WING056.WAV" | "WING057.WAV")),
                "no-target sentinel fired a target-class warning at tick {tick}: {effects:?}"
            );
        }
    }

    #[test]
    fn embedded_speed_time_gear_rule_uses_raw_dword_thresholds_and_edge_once() {
        let mut runtime = TriggerRuntime::new(crate::trigger::compile_embedded_wingman_alert_script().unwrap());
        let speed = 22 * crate::trigger::SPEED_UNIT;
        let gear = 0x4000_0000;
        runtime.evaluate(&OracleWorld { speed, gear, ..OracleWorld::default() });
        runtime.evaluate(&OracleWorld { tick: 128, speed, gear, ..OracleWorld::default() });
        runtime.set_trigger_voice_active(false);
        let effects = runtime.evaluate(&OracleWorld { tick: 1280, speed, gear, ..OracleWorld::default() });
        assert_eq!(trigger_sound_names(&effects), vec!["OCV017.WAV"]);
        runtime.set_trigger_voice_active(false);
        assert!(
            !trigger_sound_names(&runtime.evaluate(&OracleWorld { tick: 1312, speed, gear, ..OracleWorld::default() }))
                .contains(&"OCV017.WAV".to_string()),
            "PLAY is edge-once while the combined predicate remains true"
        );

        for (speed, gear) in [(speed - 1, gear), (speed, gear - 1)] {
            let mut blocked = TriggerRuntime::new(crate::trigger::compile_embedded_wingman_alert_script().unwrap());
            blocked.evaluate(&OracleWorld { speed, gear, ..OracleWorld::default() });
            blocked.evaluate(&OracleWorld { tick: 128, speed, gear, ..OracleWorld::default() });
            blocked.set_trigger_voice_active(false);
            assert!(
                !trigger_sound_names(&blocked.evaluate(&OracleWorld { tick: 1280, speed, gear, ..OracleWorld::default() }))
                    .contains(&"OCV017.WAV".to_string()),
                "speed {speed} gear {gear:x} must not satisfy the inclusive thresholds"
            );
        }
    }

    #[test]
    fn embedded_tair_tgnd_rules_use_cache_boundary_and_300_second_cooldowns() {
        let mut runtime = TriggerRuntime::new(crate::trigger::compile_embedded_wingman_alert_script().unwrap());
        runtime.evaluate(&OracleWorld { object_flags: 0x21, ..OracleWorld::default() });
        let effects = runtime.evaluate(&OracleWorld { tick: 128, object_flags: 0x21, ..OracleWorld::default() });
        assert_eq!(trigger_sound_names(&effects), vec!["WING057.WAV"]);
        runtime.set_trigger_voice_active(false);
        assert!(
            trigger_sound_names(&runtime.evaluate(&OracleWorld { tick: 256, object_flags: 0x21, ..OracleWorld::default() })).is_empty(),
            "TGND cannot repeat during its 300-second cooldown"
        );

        // 18176 is the first 128-tick validation boundary after the WING057
        // cooldown deadline at tick 18128. Airborne flags select the TAIR lane.
        let effects = runtime.evaluate(&OracleWorld { tick: 18176, object_flags: 0x31, ..OracleWorld::default() });
        assert_eq!(trigger_sound_names(&effects), vec!["WING056.WAV"]);
    }

    #[test]
    fn attrition_dword_tables_use_exact_population_rules() {
        let absent = OracleWorld { population: 0, kill_count: 0, ..OracleWorld::default() };
        let mut intact = compile(&["if", "intact, b", "then", "text, 1"]);
        assert_eq!(intact.evaluate(&absent), vec![Effect::Text { id: 1 }], "INTA is only kill_count == 0");
        let mut alive = compile(&["if", "alive, b", "then", "text, 2"]);
        assert!(alive.evaluate(&absent).is_empty());
        let mut destroyed = compile(&["if", "destroyed, b", "then", "text, 3"]);
        assert!(destroyed.evaluate(&absent).is_empty());

        let wiped = OracleWorld { population: 2, kill_count: 2, ..OracleWorld::default() };
        let mut destroyed = compile(&["if", "destroyed, b", "then", "text, 3"]);
        assert_eq!(destroyed.evaluate(&wiped), vec![Effect::Text { id: 3 }]);
    }

    #[test]
    fn win_and_lose_are_first_terminal_latch_mutually_exclusive() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "win",
            "if", "inta, a", "then", "lose",
        ]);
        assert_eq!(runtime.evaluate(&OracleWorld::default()), vec![Effect::Win]);
        assert!(runtime.evaluate(&OracleWorld::default()).is_empty());

        let mut runtime = compile(&[
            "if", "inta, a", "then", "lose",
            "if", "inta, a", "then", "win",
        ]);
        assert_eq!(runtime.evaluate(&OracleWorld::default()), vec![Effect::Lose]);
    }

    #[test]
    fn dama_uses_unscaled_hull_query_and_byte_operand() {
        let mut runtime = compile(&["if", "damage, 30", "then", "text, 1"]);
        assert_eq!(
            runtime.evaluate(&OracleWorld { hull_unscaled: 30, ..OracleWorld::default() }),
            vec![Effect::Text { id: 1 }],
            "the query is distinct from the normally scaled player hull"
        );

        let mut runtime = compile(&["if", "damage, 300", "then", "text, 2"]);
        assert_eq!(
            runtime.evaluate(&OracleWorld { hull_unscaled: 44, ..OracleWorld::default() }),
            vec![Effect::Text { id: 2 }],
            "300 truncates to the zero-extended byte operand 44"
        );
    }

    #[test]
    fn elimination_countdown_policy_matches_oracle_random_byte() {
        assert_eq!(Effect::Kill { unit: UnitRef(1) }.destruction_countdown(0x1234), Some(0x35));
        assert_eq!(Effect::Vaporize { unit: UnitRef(1) }.destruction_countdown(0xffff), Some(1));
        assert_eq!(Effect::Text { id: 1 }.destruction_countdown(0xffff), None);
    }

    #[test]
    fn time_rule_fires_only_after_deadline() {
        let mut runtime = compile(&["if", "time, 20", "then", "text, 1"]);
        assert!(runtime.evaluate(&TestWorld { tick: 0 }).is_empty());
        assert!(runtime.evaluate(&TestWorld { tick: 1200 }).is_empty());
        assert_eq!(runtime.evaluate(&TestWorld { tick: 1201 }), vec![Effect::Text { id: 1 }]);
    }

    #[test]
    fn edge_trigger_fires_once_not_per_tick() {
        let mut runtime = compile(&["if", "inta, a", "then", "text, 1"]);
        let world = TestWorld { tick: 0 };
        assert_eq!(runtime.evaluate(&world).len(), 1);
        assert_eq!(runtime.evaluate(&world).len(), 0);
        assert_eq!(runtime.evaluate(&world).len(), 0);
    }

    #[test]
    fn edge_gated_actions_in_one_clause_fire_from_the_same_evaluation_edge() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "route, V, K1", "setai, V, 128",
        ]);
        assert_eq!(
            runtime.evaluate(&TestWorld { tick: 0 }),
            vec![
                Effect::Route { unit: UnitRef(21), route: 100 },
                Effect::SetAi { unit: UnitRef(21), ai: 128 },
            ],
            "the first action's edge-byte write must not suppress siblings in the same evaluation"
        );
        assert!(runtime.evaluate(&TestWorld { tick: 0 }).is_empty(), "the shared byte still makes the rule once-only");
    }

    #[test]
    fn edge_bytes_alias_by_low_seven_rule_ordinal_bits() {
        let mut script_lines = Vec::new();
        for rule in 0..128 {
            script_lines.push("if".to_string());
            if rule == 0 {
                script_lines.push("inta, a".to_string());
                script_lines.push("then".to_string());
                script_lines.push("text, 1".to_string());
            } else {
                script_lines.push("time, 20".to_string());
                script_lines.push("then".to_string());
                script_lines.push("text, 99".to_string());
            }
        }
        script_lines.extend(["if", "inta, a", "then", "text, 2"].into_iter().map(str::to_string));
        let mut runtime = TriggerRuntime::new(compile_section(&script_lines).unwrap());
        assert_eq!(runtime.rules.len(), 129);
        assert_eq!(
            runtime.evaluate(&TestWorld { tick: 0 }),
            vec![Effect::Text { id: 1 }],
            "rule 128 shares rule zero's edge byte and cannot fire after it"
        );
    }

    #[test]
    fn edge_triggered_action_never_rearms_after_false() {
        let mut runtime = compile(&["if", "time, 20", "then", "text, 1"]);
        assert_eq!(runtime.evaluate(&TestWorld { tick: 1201 }).len(), 1);
        assert_eq!(runtime.evaluate(&TestWorld { tick: 1202 }).len(), 0);
        // No realistic world clock runs backwards; this exercises the oracle
        // state byte's once-only lifetime across a false evaluation directly.
        assert_eq!(runtime.evaluate(&TestWorld { tick: 0 }).len(), 0);
        assert_eq!(runtime.evaluate(&TestWorld { tick: 1203 }).len(), 0);
    }

    #[test]
    fn pend_fires_filename_after_halfsecond_delay() {
        let mut runtime = compile(&["if", "inta, a", "then", "pend, BASE001.wav, 3"]);
        assert!(runtime.evaluate(&TestWorld { tick: 0 }).is_empty());
        let emitted = runtime.evaluate(&TestWorld { tick: 90 });
        assert_eq!(emitted.len(), 1);
        match &emitted[0] {
            Effect::PlaySound { asset, trigger } => {
                assert!(*trigger);
                assert_eq!(asset.as_str_lossy(), "BASE001.wav");
            }
            other => panic!("unexpected effect {other:?}"),
        }
    }

    fn trigger_sound_names(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::PlaySound { asset, trigger: true } => Some(asset.as_str_lossy()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn play_defs_do_not_latch_until_trigger_voice_frees() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "play, ONE.wav",
            "if", "inta, a", "then", "play, TWO.wav",
        ]);
        let emitted = runtime.evaluate(&TestWorld { tick: 0 });
        assert_eq!(trigger_sound_names(&emitted), vec!["ONE.wav"]);
        runtime.trigger_sound_started(96, 0);

        assert!(runtime.evaluate(&TestWorld { tick: 32 }).is_empty());
        assert!(runtime.evaluate(&TestWorld { tick: 64 }).is_empty());
        let emitted = runtime.evaluate(&TestWorld { tick: 96 });
        assert_eq!(trigger_sound_names(&emitted), vec!["TWO.wav"]);
    }

    #[test]
    fn pend_arming_is_globally_serialized() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "pend, PEND1.wav, 1",
            "if", "inta, a", "then", "pend, PEND2.wav, 1",
        ]);
        assert!(runtime.evaluate(&TestWorld { tick: 0 }).is_empty());
        assert_eq!(runtime.pend_channel_deadline, 30);
        assert_eq!(runtime.states[0].pending.len(), 1);
        assert!(runtime.states[1].pending.is_empty());
        assert!(!runtime.states[1].sound_latched[0]);

        let emitted = runtime.evaluate(&TestWorld { tick: 32 });
        assert_eq!(trigger_sound_names(&emitted), vec!["PEND1.wav"]);
        assert_eq!(runtime.pend_channel_deadline, 30, "the global deadline is not ownership and is not re-zeroed");
        assert!(runtime.states[1].pending.is_empty(), "still busy voice blocks arming");
        runtime.trigger_sound_started(32, 32);

        assert!(runtime.evaluate(&TestWorld { tick: 64 }).is_empty());
        assert_eq!(runtime.pend_channel_deadline, 94);
        assert_eq!(runtime.states[1].pending.len(), 1);
        let emitted = runtime.evaluate(&TestWorld { tick: 96 });
        assert_eq!(trigger_sound_names(&emitted), vec!["PEND2.wav"]);
    }

    #[test]
    fn host_activity_overrides_duration_estimate() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "play, ONE.wav",
            "if", "inta, a", "then", "play, TWO.wav",
        ]);
        let emitted = runtime.evaluate(&TestWorld { tick: 0 });
        assert_eq!(trigger_sound_names(&emitted), vec!["ONE.wav"]);
        runtime.trigger_sound_started(10, 0);
        runtime.set_trigger_voice_active(true);
        assert!(runtime.evaluate(&TestWorld { tick: 32 }).is_empty());

        runtime.set_trigger_voice_active(false);
        let emitted = runtime.evaluate(&TestWorld { tick: 64 });
        assert_eq!(trigger_sound_names(&emitted), vec!["TWO.wav"]);
    }

    #[test]
    fn unknown_host_report_keeps_decoded_duration_fallback() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "play, ONE.wav",
            "if", "inta, a", "then", "play, TWO.wav",
        ]);
        let emitted = runtime.evaluate(&TestWorld { tick: 0 });
        assert_eq!(trigger_sound_names(&emitted), vec!["ONE.wav"]);
        runtime.trigger_sound_started(96, 0);
        runtime.set_trigger_voice_active(true);
        runtime.clear_trigger_voice_host_report();

        assert!(runtime.evaluate(&TestWorld { tick: 64 }).is_empty());
        let emitted = runtime.evaluate(&TestWorld { tick: 96 });
        assert_eq!(trigger_sound_names(&emitted), vec!["TWO.wav"]);
    }

    #[test]
    fn flash_busy_scan_retries_without_consuming_edge() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "flash, 4, 4",
            "if", "inta, a", "then", "flash, 5, 4",
        ]);
        let emitted = runtime.evaluate(&TestWorld { tick: 0 });
        assert_eq!(
            emitted,
            vec![Effect::FlashHud { slot: 4, duration_ticks: 240 }]
        );

        assert!(runtime.evaluate(&TestWorld { tick: 32 }).is_empty());
        assert!(runtime.evaluate(&TestWorld { tick: 239 }).is_empty());
        let emitted = runtime.evaluate(&TestWorld { tick: 240 });
        assert_eq!(
            emitted,
            vec![Effect::FlashHud { slot: 5, duration_ticks: 240 }]
        );
        assert!(runtime.evaluate(&TestWorld { tick: 480 }).is_empty());
    }

    #[test]
    fn squa_busy_voice_does_not_consume_cooldown() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "play, INTRO.wav",
            "if", "inta, a", "then", "squa, CHATTER.wav, 5",
        ]);
        let emitted = runtime.evaluate(&TestWorld { tick: 0 });
        assert_eq!(trigger_sound_names(&emitted), vec!["INTRO.wav"]);
        runtime.trigger_sound_started(96, 0);

        assert!(runtime.evaluate(&TestWorld { tick: 32 }).is_empty());
        assert!(runtime.evaluate(&TestWorld { tick: 64 }).is_empty());
        let emitted = runtime.evaluate(&TestWorld { tick: 96 });
        assert_eq!(trigger_sound_names(&emitted), vec!["CHATTER.wav"]);
        assert_eq!(runtime.states[1].cooldown_until, 96 + 5 * 60);
    }

    #[test]
    fn connective_chain_and() {
        let mut runtime = compile(&["if", "time, 20", "and", "inta, a", "then", "win"]);
        assert_eq!(runtime.evaluate(&TestWorld { tick: 1201 }), vec![Effect::Win]);
    }

    /// Waypoint-latch world: the oracle WAYP bitmap is sticky, so once the
    /// mover reaches the designator the condition never goes false again.
    struct StickyWaypointWorld {
        tick: i64,
        latched: bool,
    }

    impl WorldState for StickyWaypointWorld {
        fn mission_tick(&self) -> i64 { self.tick }
        fn counter_elapsed(&self) -> i64 { self.tick }
        fn unit_alive(&self, _: UnitRef) -> bool { true }
        fn unit_intact(&self, _: UnitRef) -> bool { true }
        fn unit_destroyed(&self, _: UnitRef) -> bool { false }
        fn group_eliminated(&self, _: UnitRef) -> bool { false }
        fn distance_to(&self, _: UnitRef) -> i64 { i64::MAX }
        fn player_altitude(&self) -> i64 { 0 }
        fn object_speed(&self) -> i64 { 0 }
        fn visibility(&self, _: UnitRef, _: UnitRef) -> bool { false }
        fn waypoint_reached(&self, _: UnitRef, _: UnitRef) -> bool { self.latched }
        fn facing(&self, _: UnitRef) -> bool { false }
        fn gear_value(&self) -> i64 { 0 }
        fn ammo_rockets(&self) -> i64 { 99 }
        fn ammo_hellfire(&self) -> i64 { 8 }
        fn ammo_stinger(&self) -> i64 { 0 }
        fn player_hull(&self) -> i64 { 500 }
        fn weapon_state(&self) -> i64 { 1 }
    }

    #[test]
    fn fired_waypoint_rule_never_refires_while_latch_stays_set() {
        let mut runtime = compile(&["if", "waypoint, P, A1", "then", "play, INST116.wav"]);
        let world = StickyWaypointWorld { tick: 0, latched: true };

        // Edge fires once with the voice free.
        let emitted = runtime.evaluate(&world);
        assert_eq!(trigger_sound_names(&emitted), vec!["INST116.wav"]);
        runtime.trigger_sound_started(96, 0);
        runtime.set_trigger_voice_active(true);

        // The latch never clears: hundreds of later evaluations, spanning
        // voice-busy and voice-free transitions, emit nothing further.
        for step in 1..200 {
            let tick = step * 32;
            if tick % 192 == 0 {
                runtime.set_trigger_voice_active(false);
            } else if tick % 192 == 96 {
                runtime.set_trigger_voice_active(true);
            }
            let emitted = runtime.evaluate(&StickyWaypointWorld { tick, latched: true });
            assert!(
                emitted.iter().all(|effect| !matches!(effect, Effect::PlaySound { trigger: true, .. })),
                "tick {tick}: waypoint rule re-fired while its latch stayed set: {emitted:?}"
            );
        }
        let _ = world;
    }

    #[test]
    fn deferred_waypoint_sound_fires_once_after_voice_frees() {
        let mut runtime = compile(&[
            "if", "inta, a", "then", "play, OCCUPY.wav",
            "if", "waypoint, P, A1", "then", "play, INST116.wav",
        ]);
        // Occupy the shared voice with an unrelated long sound.
        let emitted = runtime.evaluate(&StickyWaypointWorld { tick: 0, latched: false });
        assert_eq!(trigger_sound_names(&emitted), vec!["OCCUPY.wav"]);
        runtime.trigger_sound_started(320, 0);
        runtime.set_trigger_voice_active(true);

        // The waypoint latch sets while the voice is busy: the checkpoint
        // sound defers without firing.
        for tick in [32, 64, 96, 128] {
            let emitted = runtime.evaluate(&StickyWaypointWorld { tick, latched: true });
            assert!(emitted.is_empty(), "tick {tick}: deferred sound fired early");
        }

        // Voice frees: the deferred checkpoint fires exactly once, then
        // never again while the latch stays set.
        runtime.set_trigger_voice_active(false);
        let emitted = runtime.evaluate(&StickyWaypointWorld { tick: 352, latched: true });
        assert_eq!(trigger_sound_names(&emitted), vec!["INST116.wav"]);
        runtime.trigger_sound_started(96, 352);
        runtime.set_trigger_voice_active(true);
        for step in 12..100 {
            let tick = step * 32;
            let emitted = runtime.evaluate(&StickyWaypointWorld { tick, latched: true });
            assert!(
                emitted.iter().all(|effect| !matches!(effect, Effect::PlaySound { trigger: true, .. })),
                "tick {tick}: checkpoint sound repeated: {emitted:?}"
            );
        }
    }

    #[test]
    fn one_edge_byte_gates_everything_in_a_mixed_action_shape() {
        // Multi-action rules are outside the oracle's well-formed bytecode
        // stream. When the typed IR represents that shape, all edge-gated
        // actions still share the single oracle edge byte rather than using
        // independent per-action re-arming behavior.
        let mut runtime = compile(&[
            "if", "inta, a", "then", "play, OCCUPY.wav",
            "if", "inta, a", "then", "text, 6", "play, INST018.wav",
        ]);
        let emitted = runtime.evaluate(&TestWorld { tick: 0 });
        assert_eq!(trigger_sound_names(&emitted), vec!["OCCUPY.wav"]);
        assert_eq!(
            emitted.iter().filter(|effect| matches!(effect, Effect::Text { id: 6 })).count(),
            1,
            "text fires on the edge evaluation"
        );
        runtime.trigger_sound_started(32, 0);
        runtime.set_trigger_voice_active(true);

        for step in 1..10 {
            let emitted = runtime.evaluate(&TestWorld { tick: step * 32 });
            assert!(
                emitted.iter().all(|effect| !matches!(effect, Effect::Text { .. })),
                "tick {}: text repeated: {emitted:?}",
                step * 32
            );
            assert!(
                trigger_sound_names(&emitted).is_empty(),
                "tick {}: sibling sound fired after the shared edge was consumed: {emitted:?}",
                step * 32
            );
        }
    }
}
