//! Object system - flat arena, enum-dispatched behaviors.
//!
//! The oracle keys parallel state arrays by base-32 unit codes and calls
//! behaviors through type-record function pointers. Here: one owned struct
//! per object, behavior as data. Parallel arrays are a memory-layout fact,
//! not behavior - the observable semantics (unit addressing, alive counts,
//! relational flags) are what we replicate.

use cg_mission::UnitRef;

/// Object handle carried by host systems. The oracle-visible identity is
/// the raw fixed slot index: target, owner, memory, trigger, and AI links
/// naturally alias whatever object later reuses that slot. The generation
/// is retained as host constructor bookkeeping, but ordinary oracle-facing
/// access deliberately does not invalidate the handle on reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectId {
    pub index: u32,
    pub generation: u32,
}

/// Oracle object flag bits - the `.AI` type-template flag byte at record
/// `+0xad` (docs/specs/ai-behavior-spec.md §4.3), widened to `u32` by the
/// sim. Upper bits above `0xff` are host/oracle parallel-state markers,
/// not template bits.
pub mod object_flags {
    /// Loader-set template-valid bit; also set on the dead-template
    /// transition. Consumers treat a clear bit as "not a live template".
    pub const VALID: u32 = 1 << 0;
    /// Collidable - participates in collision and impact scans.
    pub const COLLIDABLE: u32 = 1 << 1;
    /// Missile/projectile ordnance type bit.
    pub const ORDNANCE: u32 = 1 << 2;
    /// Landable - accepted as a landing/ground surface.
    pub const LANDABLE: u32 = 1 << 3;
    /// Air in some `.AI` files, Goal in others - airborne aircraft and
    /// air goals share this bit.
    pub const AIRBORNE: u32 = 1 << 4;
    /// High Priority Target - the friendly-fire system's priority weight.
    pub const HIGH_PRIORITY_TARGET: u32 = 1 << 5;
    /// Bad Team - Good Target team tag.
    pub const BAD_TEAM_GOOD_TARGET: u32 = 1 << 6;
    /// Good Team - Bad Target team tag.
    pub const GOOD_TEAM_BAD_TARGET: u32 = 1 << 7;
    /// Both team-tag bits. Opposing sides carry exactly one of them.
    pub const TEAM_TAGS: u32 = BAD_TEAM_GOOD_TARGET | GOOD_TEAM_BAD_TARGET;
    /// Scan-identity mask: priority or team-tagged objects are valid
    /// scan/target candidates.
    pub const SCAN_IDENTITY: u32 = HIGH_PRIORITY_TARGET | TEAM_TAGS;
    /// Low byte is the allocator-visible flags byte; retirement zeroes it
    /// while upper host bits remain as residue.
    pub const FLAGS_BYTE: u32 = (1 << 8) - 1;
    /// The five template-sourced low bits (VALID through AIRBORNE) - the
    /// subset preserved across the flag-restore path that keeps only
    /// `flags as u8 & 0x1f`.
    pub const TEMPLATE_BITS: u32 = (1 << 5) - 1;
    /// Dead-template transition marker (see `sim::destruction`).
    pub const DEAD_TEMPLATE: u32 = 1 << 31;
}

/// What kind of thing this object is - behavior dispatch key. Variants
/// grow as the type-record census (fn-db) gets implemented; start with
/// what missions actually spawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Behavior {
    Helicopter,
    FixedWing,
    Vehicle,
    Structure,
    /// SOCK move behavior - a segmented windsock chasing mission wind.
    Windsock,
    /// Unguided rocket ordnance - the oracle's ROCK behavior.
    Projectile,
    /// Cannon/tracer ordnance - the oracle's BULL behavior.
    Bullet,
    /// Laser/designator-guided missile - the oracle's HELL tick `004a92eb`.
    /// Sidewinder ordnance shares this visual class; its own-link guidance
    /// differences are carried in the missile state.
    Hellfire,
    /// Fire-and-forget IR missile - the oracle's STGR tick `004a8f0e`.
    Stinger,
    /// Ballistic destruction fragment - the oracle's CHUNK/TOSS behavior.
    /// Not ordnance: debris can itself be hit and shot into smaller effects.
    Debris,
    Effect,
}

impl Behavior {
    /// Ordnance excluded from object-impact victim scans and blast pulses.
    pub fn is_ordnance(self) -> bool {
        matches!(self, Behavior::Projectile | Behavior::Bullet | Behavior::Hellfire | Behavior::Stinger)
    }
}

/// One simulated object. Fixed-point positions in world cell units,
/// 16.16. Fields are public within the crate - sim systems mutate them
/// directly per tick phase, mirroring the oracle's update ordering.
#[derive(Debug, Clone)]
pub struct Object {
    pub generation: u32,
    pub alive: bool,
    pub behavior: Behavior,
    /// Mission script address - the base-32 unit code when spawned as a
    /// named unit, None for dynamic spawns (projectiles etc).
    pub unit: Option<UnitRef>,
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    /// Object flags - see [`object_flags`] for the bit layout. Bits
    /// 0x20/0x40/0x80 carry the oracle target-scan priority/team validity
    /// mask; bit 0x10 is the dynamic airborne state for aircraft (and is
    /// also used as an air-goal type bit at spawn - the exact oracle
    /// flag-array separation is still open).
    pub flags: u32,
    pub damage: i64,
    /// Oracle hit-point semantics: a count-down hull value, not accumulated
    /// damage. Impacts subtract the projectile's payload; the object dies
    /// when hull reaches zero - exact equality kills. For projectiles this
    /// field IS the damage payload, mirroring the oracle reusing the one
    /// hitpoint array for both purposes.
    pub hull: i64,
    /// Ticks since spawn - projectile/effect lifetime and cadence control.
    pub age: i64,
    pub vx: i64,
    pub vz: i64,
    pub vy: i64,
    /// Attitude angles: full circle = 2^32, signed semantics for pitch/roll.
    pub pitch: u32,
    pub yaw: u32,
    pub roll: u32,
    /// Rotor speed value - the oracle's spooling channel (flight spec §8):
    /// rails at 0x40000000 fully spun, 0 stopped. Lift scales with it.
    pub rotor: i64,
    /// Blast cylinder radius in world units - meaningful only for Effect
    /// objects carrying a damage payload (the oracle's per-object radii
    /// array feeding the explosion neighbor scan, spec §9.4). Zero for
    /// everything else.
    pub blast_radius: i64,
    /// Helicopter dynamics state, meaningful only for aircraft behaviors.
    pub dynamics: crate::helicopter_dynamics::HelicopterDynamics,
}

impl Object {
    /// Template-valid bit - clear means the slot is not a live template.
    pub fn is_template_valid(&self) -> bool {
        self.flags & object_flags::VALID != 0
    }

    pub fn is_collidable(&self) -> bool {
        self.flags & object_flags::COLLIDABLE != 0
    }

    pub fn is_ordnance_typed(&self) -> bool {
        self.flags & object_flags::ORDNANCE != 0
    }

    pub fn is_landable(&self) -> bool {
        self.flags & object_flags::LANDABLE != 0
    }

    pub fn airborne(&self) -> bool {
        self.flags & object_flags::AIRBORNE != 0
    }

    pub fn is_high_priority_target(&self) -> bool {
        self.flags & object_flags::HIGH_PRIORITY_TARGET != 0
    }

    /// Team-tag bits (0xc0) - one of the two opposing tags, or none.
    pub fn team_tags(&self) -> u32 {
        self.flags & object_flags::TEAM_TAGS
    }

    /// Priority-or-team-tagged: a valid scan/target candidate class.
    pub fn has_scan_identity(&self) -> bool {
        self.flags & object_flags::SCAN_IDENTITY != 0
    }

    /// The allocator-visible low flags byte is nonzero. Retirement and
    /// kill-self zero this byte while upper host bits remain as residue.
    pub fn has_live_flags_byte(&self) -> bool {
        self.flags & object_flags::FLAGS_BYTE != 0
    }

    /// Oracle kill-self retirement: the allocator-visible low flags byte is
    /// zeroed while upper host metadata bits and all other parallel state
    /// remain as residue until a later constructor overwrites the slot.
    pub fn retire_kill_self(&mut self) {
        self.flags &= !object_flags::FLAGS_BYTE;
        self.alive = false;
    }
}

/// Canonical signed-dword object-coordinate bit pattern in the host's
/// widened `i64` representation. The oracle's x/z/y position arrays are
/// dword lanes; storing the sign-extended low dword is therefore a no-op
/// for values already in range and exactly reproduces the oracle store for
/// values that crossed either signed boundary.
#[inline]
pub fn object_position32(value: i64) -> i64 {
    cg_mission::signed_dword(value)
}

/// Add a displacement to an oracle object-position dword. Both lanes are
/// truncated to their low 32 bits and the addition wraps exactly like the
/// oracle's parallel-array `add [position],velocity` instructions.
#[inline]
pub fn object_position_add(position: i64, delta: i64) -> i64 {
    cg_mission::signed_dword_add(position, delta)
}

/// Fixed oracle object-table capacity. The byte decode at `004a7e37`
/// scans exactly slots 10..=2047 (`repne scasb` with ECX=0x7f6 starting
/// at flags+10); slots 0..=9 are the player-only subtable scanned by the
/// player-slot allocator at `004a7e73`.
pub const ORACLE_OBJECT_TABLE_SLOTS: usize = 2_048;
pub const ORACLE_PLAYER_TABLE_SLOTS: usize = 10;

/// Host-observability record of one oracle-visible object lifecycle edge:
/// a successful constructor claim (`allocated`) or the allocator-visible
/// retirement that zeroes the low flags byte (`retired`). The snapshot is
/// taken at the moment the edge occurs - constructor completion for
/// allocations, the post-behavior residue for retirements - matching the
/// oracle profiler's constructor/kill-self breakpoint captures. This is
/// trace metadata only: it never feeds back into simulation state and is
/// intentionally outside the sim digest, like
/// `behavior_constructions`.
#[derive(Debug, Clone, Copy)]
pub struct ObjectLifecycleEvent {
    pub allocated: bool,
    pub index: u32,
    pub generation: u32,
    pub flags: u32,
    pub behavior: Behavior,
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub yaw: u32,
    pub hull: i64,
}

/// Flat object table with generation-checked slots. Generations live
/// outside the object slot so they survive despawn - a respawned slot
/// always gets a fresh generation. Unlike the old growable host arena,
/// the table itself is the oracle's fixed 2048-slot domain.
struct Slot {
    generation: u32,
    obj: Option<Object>,
}

pub struct ObjectArena {
    objects: Vec<Slot>,
    /// Host diagnostic constructor totals by behavior. Unlike oracle-visible
    /// slot residue, these monotonic counts survive later slot reuse and are
    /// intentionally outside the sim digest.
    behavior_constructions: [u64; 11],
    /// Per-tick constructor/retirement edges in occurrence order. Consumers
    /// (replay event trace) drain once per simulation tick; entries carry no
    /// tick of their own so the host stamps the tick it observed them on.
    lifecycle_events: Vec<ObjectLifecycleEvent>,
    /// DAT_0046bd80 analogue: per-slot waypoint/route byte. This is a
    /// universal oracle parallel array, not a vehicle-only field.
    route_waypoint: [u8; ORACLE_OBJECT_TABLE_SLOTS],
    /// DAT_0046c580 analogue: per-slot control/state byte written by the
    /// POS loader and SETA for every object slot, independent of move verb.
    control_state: [u8; ORACLE_OBJECT_TABLE_SLOTS],
}

impl ObjectArena {
    pub fn new() -> Self {
        ObjectArena {
            objects: (0..ORACLE_OBJECT_TABLE_SLOTS)
                .map(|_| Slot { generation: 0, obj: None })
                .collect(),
            behavior_constructions: [0; 11],
            lifecycle_events: Vec::new(),
            route_waypoint: [0; ORACLE_OBJECT_TABLE_SLOTS],
            control_state: [0; ORACLE_OBJECT_TABLE_SLOTS],
        }
    }

    /// Oracle allocation vacancy test. The oracle scans only the object
    /// flags byte (`DAT_004452e0`) for zero; retirement is visible to the
    /// allocator exactly when a behavior zeroes that byte. High flag bits
    /// above the oracle byte are host metadata and never mark a slot
    /// occupied.
    fn slot_vacant(slot: &Slot) -> bool {
        match slot.obj.as_ref() {
            None => true,
            Some(object) => !object.has_live_flags_byte(),
        }
    }

    /// True when the dynamic-object allocator would find a free slot.
    /// Constructors use this before oracle-ordered RNG consumption: the
    /// allocation claim precedes random initialization in the oracle.
    pub fn can_claim_dynamic(&self) -> bool {
        self.objects[ORACLE_PLAYER_TABLE_SLOTS..]
            .iter()
            .any(Self::slot_vacant)
    }

    /// First vacancy the oracle dynamic allocator would claim. This is a
    /// diagnostic counterpart to `can_claim_dynamic`; allocation itself still
    /// rescans because constructor-time mutations may intervene.
    pub fn first_dynamic_vacancy(&self) -> Option<u32> {
        (ORACLE_PLAYER_TABLE_SLOTS..ORACLE_OBJECT_TABLE_SLOTS)
            .find(|&index| Self::slot_vacant(&self.objects[index]))
            .map(|index| index as u32)
    }

    /// Occupied slots in the oracle dynamic-object range 10..=2047. Residue
    /// whose low flags byte is zero is vacant and therefore not counted.
    pub fn occupied_dynamic_slots(&self) -> usize {
        self.objects[ORACLE_PLAYER_TABLE_SLOTS..]
            .iter()
            .filter(|slot| !Self::slot_vacant(slot))
            .count()
    }

    fn behavior_metric_index(behavior: Behavior) -> usize {
        match behavior {
            Behavior::Helicopter => 0,
            Behavior::FixedWing => 1,
            Behavior::Vehicle => 2,
            Behavior::Structure => 3,
            Behavior::Windsock => 4,
            Behavior::Projectile => 5,
            Behavior::Bullet => 6,
            Behavior::Hellfire => 7,
            Behavior::Stinger => 8,
            Behavior::Debris => 9,
            Behavior::Effect => 10,
        }
    }

    /// Monotonic host diagnostic: successful constructor count for one
    /// behavior, regardless of later retirement or slot reuse. This is not
    /// oracle state and is deliberately excluded from `digest`.
    pub fn behavior_construction_count(&self, behavior: Behavior) -> u64 {
        self.behavior_constructions[Self::behavior_metric_index(behavior)]
    }

    fn note_constructor_success(&mut self, behavior: Behavior) {
        self.behavior_constructions[Self::behavior_metric_index(behavior)] += 1;
    }

    fn lifecycle_snapshot(allocated: bool, index: usize, object: &Object) -> ObjectLifecycleEvent {
        ObjectLifecycleEvent {
            allocated,
            index: index as u32,
            generation: object.generation,
            flags: object.flags,
            behavior: object.behavior,
            x: object.x,
            z: object.z,
            alt: object.alt,
            yaw: object.yaw,
            hull: object.hull,
        }
    }

    /// Record the allocator-visible retirement edge for one slot. The
    /// oracle kill-self path zeroes only the low flags byte and leaves every
    /// other parallel field as residue, so the snapshot is taken from that
    /// residue exactly as the profiler's retire breakpoint observes it.
    /// Vacant/despawned slots have no oracle-visible object and record
    /// nothing.
    pub fn record_lifecycle_retirement(&mut self, index: u32) {
        let Some(slot) = self.objects.get(index as usize) else {
            return;
        };
        let Some(object) = slot.obj.as_ref() else {
            return;
        };
        self.lifecycle_events
            .push(Self::lifecycle_snapshot(false, index as usize, object));
    }

    /// Drain the lifecycle edges observed since the last drain, preserving
    /// occurrence order. Replay drivers call this once per simulation tick.
    pub fn take_lifecycle_events(&mut self) -> Vec<ObjectLifecycleEvent> {
        std::mem::take(&mut self.lifecycle_events)
    }

    /// Oracle dynamic-object allocation. Scan upward from slot 10 and
    /// claim the first vacant slot. On exhaustion the oracle performs no
    /// initialization and unwinds the constructor call (`mov edi,ebx;
    /// pop eax; ret` at `004a7e6f`), which is represented here by `None`:
    /// the caller must drop the construction and all post-allocation
    /// registration side effects.
    pub fn try_spawn(&mut self, mut object: Object) -> Option<ObjectId> {
        let slot = (ORACLE_PLAYER_TABLE_SLOTS..ORACLE_OBJECT_TABLE_SLOTS)
            .find(|&index| Self::slot_vacant(&self.objects[index]))?;
        let generation = self.objects[slot].generation.wrapping_add(1);
        let behavior = object.behavior;
        object.generation = generation;
        object.alive = true;
        self.objects[slot] = Slot { generation, obj: Some(object) };
        self.note_constructor_success(behavior);
        if let Some(stored) = self.objects[slot].obj.as_ref() {
            self.lifecycle_events
                .push(Self::lifecycle_snapshot(true, slot, stored));
        }
        Some(ObjectId { index: slot as u32, generation })
    }

    /// Infallible convenience for tests and construction paths where table
    /// exhaustion is impossible by contract. Oracle constructor paths must
    /// use `try_spawn` so saturation silently drops the object instead.
    pub fn spawn(&mut self, object: Object) -> ObjectId {
        self.try_spawn(object).expect("oracle dynamic object table exhausted")
    }

    /// Oracle player-object allocation. The separate player allocator at
    /// `004a7e73` scans only slots 0..=9 upward. Single-player missions
    /// therefore place the player in slot zero even though mission objects
    /// are constructed before player initialization.
    pub fn try_spawn_player(&mut self, mut object: Object) -> Option<ObjectId> {
        let slot = (0..ORACLE_PLAYER_TABLE_SLOTS)
            .find(|&index| Self::slot_vacant(&self.objects[index]))?;
        let generation = self.objects[slot].generation.wrapping_add(1);
        let behavior = object.behavior;
        object.generation = generation;
        object.alive = true;
        self.objects[slot] = Slot { generation, obj: Some(object) };
        self.note_constructor_success(behavior);
        if let Some(stored) = self.objects[slot].obj.as_ref() {
            self.lifecycle_events
                .push(Self::lifecycle_snapshot(true, slot, stored));
        }
        Some(ObjectId { index: slot as u32, generation })
    }

    pub fn spawn_player(&mut self, object: Object) -> ObjectId {
        self.try_spawn_player(object).expect("oracle player object table exhausted")
    }

    /// Write the oracle's universal per-object route/control byte lanes
    /// (`DAT_0046bd80`/`DAT_0046c580`). The POS loader performs this write
    /// for every successfully constructed placement after the constructor
    /// hook returns, regardless of the object's move verb. As with oracle
    /// object identity, the generation in `id` is irrelevant: the fixed slot
    /// index alone selects the parallel-array entry.
    pub fn write_route_control(&mut self, id: ObjectId, route: u8, control: u8) -> bool {
        let Some(index) = usize::try_from(id.index).ok().filter(|&index| index < ORACLE_OBJECT_TABLE_SLOTS) else {
            return false;
        };
        self.route_waypoint[index] = route;
        self.control_state[index] = control;
        true
    }

    /// Read the universal route/control byte lanes for one fixed object slot.
    pub fn route_control(&self, id: ObjectId) -> Option<(u8, u8)> {
        let index = usize::try_from(id.index).ok()?;
        if index >= ORACLE_OBJECT_TABLE_SLOTS {
            return None;
        }
        Some((self.route_waypoint[index], self.control_state[index]))
    }

    pub fn get(&self, id: ObjectId) -> Option<&Object> {
        self.objects.get(id.index as usize)?.obj.as_ref()
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.objects.get_mut(id.index as usize)?.obj.as_mut()
    }

    /// Despawn: the slot becomes vacant immediately and generation advances
    /// on respawn so stale handles miss. Runtime oracle paths normally retire
    /// by zeroing the flags byte rather than calling this host helper.
    pub fn despawn(&mut self, id: ObjectId) {
        if self.get(id).is_some() {
            self.objects[id.index as usize].obj = None;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Object> {
        self.objects.iter().filter_map(|slot| slot.obj.as_ref())
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Object> {
        self.objects.iter_mut().filter_map(|slot| slot.obj.as_mut())
    }

    /// Size of the fixed oracle object-table domain, including vacant slots.
    /// This is always 2048; it is not a live-object or high-water count.
    pub fn len(&self) -> usize {
        self.objects.len()
    }

    /// Immutable access by arena slot index without generation checking.
    /// Internal scan systems iterate the table circularly by slot and test
    /// generation-correct handles only when producing them.
    pub fn get_index(&self, index: u32) -> Option<&Object> {
        self.objects.get(index as usize)?.obj.as_ref()
    }

    /// The slot's allocation generation. Generation 0 with a vacant slot is
    /// the never-allocated state - the oracle leaves such slots' sparse
    /// state lanes at their zeroed residue rather than writing them.
    pub fn slot_generation(&self, index: u32) -> u32 {
        self.objects.get(index as usize).map(|slot| slot.generation).unwrap_or(0)
    }

    /// Immutable iteration with arena slot indices. Internal systems use
    /// this for collision snapshots where identity matters.
    pub fn iter_indexed(&self) -> impl Iterator<Item = (u32, &Object)> {
        self.objects
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| slot.obj.as_ref().map(|object| (index as u32, object)))
    }

    /// Internal-system mutable access by arena slot index. External callers
    /// should prefer generation-checked ObjectId access.
    pub fn get_mut_index(&mut self, index: u32) -> Option<&mut Object> {
        self.objects.get_mut(index as usize)?.obj.as_mut()
    }

    /// Mutable iteration with slot indices - identity comparison for
    /// ObjectId-carrying consumers like the sim's player lookup.
    pub fn iter_mut_indexed(&mut self) -> impl Iterator<Item = (u32, &mut Object)> {
        self.objects
            .iter_mut()
            .enumerate()
            .filter_map(|(index, slot)| slot.obj.as_mut().map(|object| (index as u32, object)))
    }

    /// Live neighbor-scan rows captured at one slot's turn inside the
    /// ascending object pass. The oracle `0044fccd` scan reads the victim
    /// slot's current flag/position lanes, so objects already integrated
    /// this tick report post-move state and objects retired this tick
    /// report cleared flags - neither is visible in the pre-phase
    /// collision snapshot. Rows stay in slot order for binary search.
    pub fn neighbor_scan_rows(&self) -> Vec<(u32, i64, i64, i64, Behavior, u32)> {
        self.objects
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                slot.obj.as_ref().map(|object| {
                    (
                        index as u32,
                        object.x,
                        object.z,
                        object.alt,
                        object.behavior,
                        object.flags & object_flags::FLAGS_BYTE,
                    )
                })
            })
            .collect()
    }

    /// Find an object by its mission unit code - the trigger runtime's
    /// addressing path.
    pub fn by_unit(&self, unit: UnitRef) -> Option<&Object> {
        self.iter().find(|object| object.unit == Some(unit))
    }

    /// Stable digest of the exact arena state, including vacant-slot and
    /// generation layout. Replay validation uses this as the object-system
    /// portion of the whole-sim digest; iteration-order-dependent maps are
    /// handled by their owners separately.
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
        fn behavior_code(behavior: Behavior) -> u8 {
            match behavior {
                Behavior::Helicopter => 0,
                Behavior::FixedWing => 1,
                Behavior::Vehicle => 2,
                Behavior::Structure => 3,
                Behavior::Windsock => 4,
                Behavior::Projectile => 5,
                Behavior::Bullet => 6,
                Behavior::Hellfire => 7,
                Behavior::Stinger => 8,
                Behavior::Debris => 9,
                Behavior::Effect => 10,
            }
        }
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        mix_u64(&mut hash, self.objects.len() as u64);
        for slot in &self.objects {
            mix_u64(&mut hash, u64::from(slot.generation));
            let Some(object) = slot.obj.as_ref() else {
                mix(&mut hash, 0);
                continue;
            };
            mix(&mut hash, 1);
            mix_u64(&mut hash, u64::from(object.generation));
            mix_bool(&mut hash, object.alive);
            mix(&mut hash, behavior_code(object.behavior));
            match object.unit {
                Some(unit) => {
                    mix(&mut hash, 1);
                    mix_u64(&mut hash, u64::from(unit.0));
                }
                None => mix(&mut hash, 0),
            }
            for value in [object.x, object.z, object.alt, object.damage, object.hull, object.age, object.vx, object.vz, object.vy, object.rotor, object.blast_radius] {
                mix_i64(&mut hash, value);
            }
            for value in [object.flags, object.pitch, object.yaw, object.roll] {
                mix_u64(&mut hash, u64::from(value));
            }
            let dynamics = &object.dynamics;
            for value in [
                dynamics.rotor_rail,
                dynamics.rotor_out,
                dynamics.collective_eff,
                dynamics.stress,
                dynamics.rotor_health,
                dynamics.engine_health,
                dynamics.avionics_health,
                dynamics.armament_health,
                dynamics.stability_health,
                dynamics.gear_health,
                dynamics.gear_channel,
                dynamics.descent,
                dynamics.lift_inst,
                dynamics.agl,
                dynamics.agl_prev,
                dynamics.agl_prev2,
                dynamics.target,
                dynamics.external_altitude_target,
                dynamics.gear_offset,
                dynamics.yaw_rate,
                dynamics.gun_elevation,
                dynamics.desired_gun_elevation,
                dynamics.gun_azimuth,
                dynamics.desired_gun_azimuth,
                dynamics.rocket_pitch_offset,
                dynamics.desired_rocket_pitch_offset,
                dynamics.airspeed,
            ] {
                mix_i64(&mut hash, i64::from(value));
            }
            // Multi-cannon extension lanes are hashed only when nonzero so
            // stock single-cannon digests remain byte-identical even though
            // the state object gained the lanes.
            for value in [
                dynamics.secondary_gun_elevation,
                dynamics.desired_secondary_gun_elevation,
                dynamics.secondary_gun_azimuth,
                dynamics.desired_secondary_gun_azimuth,
                i32::from(dynamics.active_cannon_mount),
            ] {
                if value != 0 {
                    mix_i64(&mut hash, i64::from(value));
                }
            }
            // Beam-rider lanes are also conditional so stock aircraft and
            // stock Hellfire digests remain byte-identical.
            for (lane, value) in [
                dynamics.beam_pitch_offset,
                dynamics.desired_beam_pitch_offset,
                dynamics.beam_yaw_offset,
                dynamics.desired_beam_yaw_offset,
                i32::from(dynamics.beam_flags),
            ]
            .into_iter()
            .enumerate()
            {
                if value != 0 {
                    // The lane tag keeps equally-valued pitch/yaw servo states
                    // distinguishable while remaining invisible when every
                    // beam lane is zero.
                    mix_i64(&mut hash, lane as i64 + 1);
                    mix_i64(&mut hash, i64::from(value));
                }
            }
            for value in [
                dynamics.rotor_angle,
                dynamics.last_hit_bearing,
                dynamics.fire_gate_pitch,
                dynamics.fire_gate_yaw,
                dynamics.fire_gate_roll,
                dynamics.sideslip,
                dynamics.rng,
            ] {
                mix_u64(&mut hash, u64::from(value));
            }
            for value in [dynamics.rotor_moving, dynamics.rotor_reversing, dynamics.gear_moving, dynamics.gear_reversing] {
                mix_bool(&mut hash, value);
            }
        }
        hash
    }
}

impl Default for ObjectArena {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heli() -> Object {
        Object {
            generation: 0,
            alive: true,
            behavior: Behavior::Helicopter,
            unit: None,
            x: 0,
            z: 0,
            alt: 0,
            flags: 0x30,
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
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        }
    }

    #[test]
    fn object_position_add_wraps_both_signed_dword_boundaries() {
        assert_eq!(
            object_position_add(i64::from(i32::MAX) - 2, 4),
            i64::from(i32::MIN) + 1,
        );
        assert_eq!(
            object_position_add(i64::from(i32::MIN) + 2, -4),
            i64::from(i32::MAX) - 1,
        );
        // A widened noncanonical input is truncated before the add, matching
        // the oracle dword store rather than preserving high host-only bits.
        assert_eq!(object_position_add((1i64 << 32) + 7, 1), 8);
        assert_eq!(object_position32((1i64 << 32) - 1), -1);
    }

    #[test]
    fn raw_slot_handles_alias_respawned_oracle_slots() {
        let mut arena = ObjectArena::new();
        let first = arena.spawn(heli());
        arena.despawn(first);
        assert!(arena.get(first).is_none());
        let second = arena.spawn(heli());
        assert_eq!(first.index, second.index, "low-fit oracle allocation reuses the vacant slot");
        assert_ne!(first.generation, second.generation, "host constructor generations still differ");
        assert!(arena.get(first).is_some(), "oracle raw slot identity aliases the new occupant");
        assert!(arena.get(second).is_some());
    }

    #[test]
    fn zero_low_flags_byte_makes_dynamic_slot_reusable() {
        let mut arena = ObjectArena::new();
        let first = arena.spawn(heli());
        assert_eq!(first.index, ORACLE_PLAYER_TABLE_SLOTS as u32);
        arena.get_mut(first).unwrap().retire_kill_self();
        let second = arena.spawn(heli());
        assert_eq!(second.index, first.index);
    }

    #[test]
    fn route_control_lanes_are_universal_fixed_slot_bytes() {
        let mut arena = ObjectArena::new();
        let id = arena.spawn(heli());
        assert_eq!(arena.route_control(id), Some((0, 0)));
        assert!(arena.write_route_control(id, 0x21, 0x99));
        assert_eq!(arena.route_control(id), Some((0x21, 0x99)));
        assert!(!arena.write_route_control(
            ObjectId { index: ORACLE_OBJECT_TABLE_SLOTS as u32, generation: 0 },
            1,
            1,
        ));
    }

    #[test]
    fn unit_lookup() {
        let mut arena = ObjectArena::new();
        let mut object = heli();
        object.unit = Some(UnitRef(22));
        arena.spawn(object);
        assert!(arena.by_unit(UnitRef(22)).is_some());
        assert!(arena.by_unit(UnitRef(23)).is_none());
    }
}
