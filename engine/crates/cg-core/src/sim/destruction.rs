use super::*;
use cg_mission::{oracle_angle_degrees, position_units_for_feet as feet};

mod death;
mod emit;
mod kill;
mod scan;
mod visibility;

/// Internal high bit marking that an object's visible type has advanced to
/// its dead/wreck template. The oracle represents this by the type pointer;
/// the renderer needs an explicit analogue because its bindings are typed.
pub const OBJECT_DEAD_FLAG: u32 = 1 << 31;

/// Destruction constants byte-verified in the oracle specs.
pub const AIRBORNE_DEATH_DEBRIS: usize = 12;
/// Guided-missile impact fragment count: `mov [42e1f0],5` at the three
/// oracle hit-path callsites 004a90fd/004a9503/004a98c3 inside the
/// STINGER-class and HELL/Sidewinder-class ordnance verbs. The five
/// constructors run inside the projectile's own verb on any non-owner hit
/// and inherit the projectile's kinematics - they are not part of the
/// victim's destruction transition.
pub const AIRBORNE_DEATH_FIRST_DEBRIS: usize = 5;
/// The HELO death path's deferred eight-fragment burst, emitted on the
/// wreck's first `FallingWreck` tick alongside the air explosion.
pub const AIRBORNE_FALL_ENTRY_DEBRIS: usize = 8;
/// The AIRP contact-death burst 0x45cf9c..0x45cfb7 - twelve CHUNK
/// constructors (0x4386d1, ebx=0xc) before the 0x4a863a tail-call.
pub const AIRP_GROUND_DEATH_CHUNKS: usize = 12;
pub const GENERIC_GROUND_DEATH_DEBRIS: usize = 6;
pub const GROUND_DEATH_TIMER_TICKS: i64 = 15;
pub const VEHICLE_DEATH_DEBRIS: usize = 10;
pub const VEHICLE_DEAD_ACTIVATION_TICKS: i64 = 30;
pub const BUST_DEATH_DEBRIS: usize = 25;
pub const COLL_DEATH_DEBRIS: usize = 15;
pub const COLL_SECONDARY_DEBRIS: usize = 10;
pub const TOWR_INITIAL_DEBRIS: usize = 4;
pub const TOWR_FINAL_DEBRIS: usize = 10;
pub const TOWR_TILT_PER_TICK: u32 = oracle_angle_degrees(1);
pub const TOWR_TILT_CAP: u32 = oracle_angle_degrees(85);
pub const COLL_SINK_PER_TICK: i64 = -13_107;
pub const WATER_WRECK_SINK_PER_TICK: i64 = -2_184;
/// CHUNK hitpoints installed by constructor `004386d1` from the type
/// record's `+0xa0` field - the capture shows the lane at `DAT_0046cd80`
/// holding 1 per chunk.
pub const DEBRIS_HP: i64 = 1;

/// LOCO/BOXC waypoint-capture radius at `00438f91`, in oracle position units.
const LOCO_ROUTE_CAPTURE_RANGE: i64 = feet(100);

/// Byte-decoded fire scale installed by oracle constructor 004a9cd0.
pub(super) const FIRE_SCALE: i64 = 87_381;

/// Dead/wreck type-template facts needed by the destruction runtime. This
/// is the independent-Rust analogue of the adjacent 0x100-byte type record.
#[derive(Debug, Clone)]
pub struct DeadTypeRegistration {
    pub type_index: u32,
    pub family: MoveFamily,
    pub flags: u32,
    pub hit_points: i64,
    pub collision: CollisionProfile,
}

/// Live type-template facts registered by the mission object spawner.
#[derive(Debug, Clone)]
pub struct ObjectTypeRegistration {
    pub type_index: u32,
    pub family: MoveFamily,
    pub flags: u32,
    pub hit_points: i64,
    /// .AI object-class byte at type record +0xac. Class 6 is the oracle's
    /// support/FARP class used by the depot-resupply cascade.
    pub object_class: i32,
    /// Adjacent live/dead type replacement when the mission table supports
    /// the oracle's +0x100-byte type-record advance.
    pub dead: Option<DeadTypeRegistration>,
    /// Upper vertical extent used by COLL final-removal depth. This duplicates
    /// `collision.upper_extent` for the destruction path's direct byte analogue
    /// of template+0x9c.
    pub upper_extent: i64,
    /// Exact first-part type-record collision geometry.
    pub collision: CollisionProfile,
    /// Type-record `+0x30` mount table: the part-0 model's raw 3DO attachment
    /// records `(x, y, z)` in authored units. The NPC weapon-fire paths index
    /// this table through oracle helper `00428b71` (HELO verb: index 7 for
    /// cannon, `(hardpoint parity & 1) + 5` for ordnance) and through the
    /// transform-stack helper `00425744` (ground-turret verbs: index 0).
    pub body_attachments: Vec<[i32; 3]>,
    /// Type-record `+0x34` mount table: the part-1 (turret) model's raw 3DO
    /// attachment records consumed by oracle `00425744` in the ground-turret
    /// weapon tails at `0045a39c`/`0045a773`/`0045ab61`/`0045af08`. The
    /// bullet verbs index attachment 0; the GUN3 missile/rocket discharge
    /// alternates `(barrel parity & 1) + 2` after toggling `DAT_004a3580`.
    pub turret_attachments: Vec<[i32; 3]>,
    /// The part-2 (gun/barrel) model's raw 3DO attachment records. The
    /// oracle never chained the gun part into its NPC discharge tails, but
    /// the high-detail gun models author their barrel tip at attachment 0
    /// (M109: 15ft forward of the pivot, T-80: 20ft), which is what the
    /// player-visible muzzle chain consumes so tracer fire leaves the end
    /// of the barrel rather than the turret pivot.
    pub gun_attachments: Vec<[i32; 3]>,
}

impl ObjectTypeRegistration {
    pub fn unregistered(family: MoveFamily) -> Self {
        let behavior = match family {
            MoveFamily::GroundVehicle => crate::object::Behavior::Vehicle,
            MoveFamily::Aircraft => crate::object::Behavior::Helicopter,
            _ => crate::object::Behavior::Structure,
        };
        let collision = CollisionProfile::fallback(behavior);
        ObjectTypeRegistration {
            type_index: u32::MAX,
            family,
            flags: 0,
            hit_points: 0,
            object_class: 0,
            dead: None,
            upper_extent: collision.upper_extent,
            collision,
            body_attachments: Vec::new(),
            turret_attachments: Vec::new(),
            gun_attachments: Vec::new(),
        }
    }
}

/// Exact animated/destructible structure move verbs relevant to the
/// collapse family. cg-mission's coarser MoveFamily cannot currently carry
/// TIPS, so the raw verb can be installed through cg-core's auxiliary
/// registration API without changing existing host struct literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StructureMoveVerb {
    None,
    Fuel,
    Tips,
    Funs,
    Towr,
    Bust,
    Coll,
    Null,
    /// PUFF ambient scatter-emitter verb `0043915c`.
    Puff,
    /// CPUF ambient scatter-emitter verb `00439229`.
    Cpuf,
    /// Shared LOCO/BOXC train-consist verb `00438eed`: z-ordered parent
    /// chain feeding a common speed lane, phased jitter draw, route
    /// following, and a terrain-probe despawn tail.
    Loco,
}

impl StructureMoveVerb {
    fn from_family(family: MoveFamily) -> Self {
        match family {
            MoveFamily::Fuel => Self::Fuel,
            MoveFamily::Funs => Self::Funs,
            MoveFamily::Towr => Self::Towr,
            MoveFamily::Bust => Self::Bust,
            MoveFamily::Coll => Self::Coll,
            MoveFamily::Null => Self::Null,
            _ => Self::None,
        }
    }

    pub(super) fn from_move_verb(verb: &str) -> Self {
        match verb.to_ascii_uppercase().as_str() {
            "FUEL" => Self::Fuel,
            "TIPS" => Self::Tips,
            "FUNS" => Self::Funs,
            "TOWR" | "SOCK" => Self::Towr,
            "BUST" => Self::Bust,
            "COLL" => Self::Coll,
            "NULL" => Self::Null,
            "PUFF" => Self::Puff,
            "CPUF" => Self::Cpuf,
            // LOCO 0043xxxx/BOXC install the same consist verb 00438eed:
            // locomotive heads and boxcar/flatcar children share one body.
            "LOCO" | "BOXC" => Self::Loco,
            _ => Self::None,
        }
    }

    /// The PUFF/CPUF emitter verbs are deliberately excluded: their
    /// frame/emission prologue runs at the object's own slot inside the
    /// ascending scan (see `tick_puff_emitter_verb`), so the post-scan
    /// destruction pass must not advance those lanes a second time.
    fn animated(self) -> bool {
        matches!(
            self,
            Self::Fuel | Self::Tips | Self::Funs | Self::Towr | Self::Bust | Self::Coll
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeathPhase {
    Live,
    GroundTimer,
    VehicleTransition,
    FallingWreck,
    SinkingWreck,
    PersistentWreck,
    BustCountdown,
    CollCountdown,
    CollSinking,
    TowerCountdown,
    TowerTopple,
    FunsCountdown,
    FuelCountdown,
    TipsCountdown,
    TipsTopple,
    DropFalling,
    DropLanded,
    DropSinking,
}

#[derive(Debug, Clone)]
pub(super) struct DestructionState {
    pub(super) registration: ObjectTypeRegistration,
    /// Fixed object-table slot owning this destruction state. Oracle damage
    /// and kill bookkeeping parallel arrays are slot-indexed even though the
    /// host registrations are generation-keyed.
    pub(super) object_slot: u32,
    /// DAT_0049ed80 analogue for this victim: the owner-link slot of the
    /// ordnance or effect whose fatal central damage most recently charged
    /// the kill. Constructors initialize the lane to the victim's own slot.
    pub(super) damage_source: i64,
    /// Victim instance flags as they were when the fatal hull state entered
    /// destruction. Oracle kill classification reads the victim's team and
    /// priority bits before death control masks those scanner bits away.
    pub(super) scoring_flags: u32,
    pub(super) current_family: MoveFamily,
    pub(super) current_type_index: u32,
    pub(super) current_collision: CollisionProfile,
    /// Current unsigned detection-radius dword (oracle DAT_00469580). The
    /// spawn constructor initializes it from the live type; PLYR/caseD then
    /// rewrites the player entry dynamically every tick. Dead-type
    /// retemplating must not recompute it from the replacement collision
    /// hull or replacement flags.
    pub(super) detection_radius: u32,
    pub(super) phase: DeathPhase,
    /// DAT_0049cd80 analogue - the shared damage/death countdown. Weapon
    /// damage forces this cell to 1; direct hull/KILL writes do not.
    pub(super) death_count: i64,
    pub(super) kill_bookkept: bool,
    pub(super) collapse_burst_done: bool,
    pub(super) tower_initial_burst_done: bool,
    /// COLL stores the collapse-start y in its own cell; final removal is
    /// measured from that stored reference, never resampled terrain.
    pub(super) collapse_reference_alt: i64,
    pub(super) collapse_replacement_done: bool,
    /// Raw structure verb and move-parameter bytes from type record
    /// +0xae/+0xaf/+0xb0 (control/frame-count/rate). cg-mission's coarse
    /// family is insufficient for TIPS, so the raw verb is retained here.
    pub(super) structure_verb: StructureMoveVerb,
    pub(super) move_control: u8,
    pub(super) move_frames: u8,
    pub(super) move_rate: u8,
    /// DAT_00484d80/DAT_00492d80 analogues: animation accumulator and frame
    /// cell. Frame arithmetic is byte-wise exactly like the oracle.
    pub(super) animation_accum: u32,
    pub(super) frame: u32,
    /// DAT_00486d80 analogue - the per-object emission counter lane the
    /// oracle's common-init body seeds from its second master-RNG draw
    /// (`00437247`) and the PUFF/CPUF emitter verbs increment every tick.
    pub(super) emission_counter: u32,
    /// DAT_00498d80 analogue: the LOCO/BOXC consist speed lane. The head
    /// (no consist car ahead in +z) integrates the brake/accelerate ramp
    /// each verb call; children copy the parent's stored value at call
    /// time, so cars whose parent occupies a higher scan slot see it one
    /// tick stale - exactly like the oracle's sequential scan.
    pub(super) loco_speed: i64,
    /// DAT_0048ad80 analogue for train cars: slot of the z-nearest consist
    /// car ahead, or -1 on the head. `i64::MIN` until the lazy first-call
    /// resolution over the live car table runs.
    pub(super) loco_parent: i64,
    /// DAT_00476d80 analogue: the phased rock target lane fed by the
    /// speed-gated jitter draw (00439077), `draw >> 6`.
    pub(super) loco_rock_target: i64,
    /// DAT_00466d80 activity/sound byte and DAT_004a2d80 once-only gate.
    pub(super) activity_byte: u8,
    pub(super) state_byte: u8,
    /// The airborne-death eight-fragment burst and its paired sar-9 kicks
    /// belong to the FALL verb's first invocation - the death turn itself.
    /// Set at the Live→FallingWreck transition and consumed by the first
    /// FallingWreck tick, which plays the burst but performs no motion.
    pub(super) fall_entry_burst_pending: bool,
}

impl DestructionState {
    pub(super) fn new(registration: ObjectTypeRegistration, object_flags: u32, object_slot: u32) -> Self {
        let current_family = registration.family;
        let current_type_index = registration.type_index;
        let current_collision = registration.collision;
        let detection_radius =
            spawn_detection_radius(current_collision.coarse_radius as u32, object_flags);
        DestructionState {
            registration,
            object_slot,
            damage_source: i64::from(object_slot),
            scoring_flags: object_flags,
            current_family,
            current_type_index,
            current_collision,
            detection_radius,
            phase: DeathPhase::Live,
            death_count: 0,
            kill_bookkept: false,
            collapse_burst_done: false,
            tower_initial_burst_done: false,
            collapse_reference_alt: 0,
            collapse_replacement_done: false,
            structure_verb: StructureMoveVerb::from_family(current_family),
            move_control: 0,
            move_frames: 0,
            move_rate: 0,
            emission_counter: 0,
            loco_speed: 0,
            loco_parent: i64::MIN,
            loco_rock_target: 0,
            animation_accum: 0,
            frame: 0,
            activity_byte: 0,
            state_byte: 0,
            fall_entry_burst_pending: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum DeathEvent {
    Debris {
        count: usize,
        x: i64,
        z: i64,
        alt: i64,
        vx: i64,
        vy: i64,
        vz: i64,
        /// Oracle `DAT_0048ad80` parent link: the dying object's slot index,
        /// installed by debris factory `004386d1` so the fragment ignores its
        /// parent wreck in the later TOSS object scan.
        parent: u32,
    },
    TerrainExplosion {
        x: i64,
        z: i64,
        alt: i64,
    },
    AirExplosion {
        x: i64,
        z: i64,
        alt: i64,
    },
    NukeExplosion {
        x: i64,
        z: i64,
        alt: i64,
    },
    Fire {
        x: i64,
        z: i64,
        alt: i64,
    },
    /// Persistent type-0xd FIRE constructor `004a9cd0` without the separate
    /// 004a88d2 smoke emitter.
    PersistentFire {
        x: i64,
        z: i64,
        alt: i64,
    },
    /// Invisible 004a88d2 smoke-plume emitter without the persistent FIRE
    /// object. COLL uses this independently at its zero-count event.
    SmokeEmitter {
        x: i64,
        z: i64,
        alt: i64,
    },
    /// COLL's separate adjacent-type replacement object (`type+0x100`);
    /// the original object remains in its own sinking slot.
    Replacement {
        x: i64,
        z: i64,
        alt: i64,
        yaw: u32,
        registration: ObjectTypeRegistration,
    },
    /// The FALL entry tail's second attitude kick (oracle draw site
    /// `0x00459300`). On the wreck's first airborne post-death tick the two
    /// sar-9 kicks straddle the deferred eight-fragment burst and the
    /// type-0xb explosion - the first kick draws inline in the verb while
    /// this event defers the second so its master-RNG value binds after the
    /// burst draws, exactly like the oracle's draw sequence.
    FallPitchKick {
        index: u32,
    },
    /// Zero the source object's oracle flags byte at the exact constructor
    /// ordering point represented by the surrounding events. Destruction
    /// events are materialized only after the object's behavior clone is
    /// written back, so retirement must be part of the event stream rather
    /// than a premature direct write.
    RetireFlags {
        index: u32,
    },
}

impl Sim {
    /// Diagnostic snapshot of destruction-phase occupancy for session-level
    /// termination tests: `(slot, generation, phase, death_count, hull,
    /// alive, alt, collapse_reference_alt, registration.upper_extent)` per
    /// registered destruction state, sorted by slot. `hull`/`alive`/`alt`
    /// are only populated when the slot's current object still carries the
    /// state's generation; otherwise they are `i64::MIN`/`false`.
    pub fn destruction_phase_snapshot(
        &self,
    ) -> Vec<(u32, u32, String, i64, i64, bool, i64, i64, i64)> {
        let mut rows: Vec<_> = self
            .destruction
            .iter()
            .map(|(&key, state)| {
                let index = (key >> 32) as u32;
                let generation = key as u32;
                let object = self.objects.get_index(index).filter(|o| o.generation == generation);
                (
                    index,
                    generation,
                    format!("{:?}", state.phase),
                    state.death_count,
                    object.map(|o| o.hull).unwrap_or(i64::MIN),
                    object.map(|o| o.alive).unwrap_or(false),
                    object.map(|o| o.alt).unwrap_or(i64::MIN),
                    state.collapse_reference_alt,
                    state.registration.upper_extent,
                )
            })
            .collect();
        rows.sort_by_key(|row| row.0);
        rows
    }
}

/// CHUNK first-part (`DEB01.3DO`) type-record collision geometry after the
/// binder's `scale_extent` conversion (ai-behavior-spec §5.6): horizontal
/// radius type+0x90 = 107824, vertical span type+0x98/+0x9c =
/// -99789..=56498 object units.
pub(super) const DEBRIS_COLLISION_SHAPE: super::ordnance::OrdnanceCollisionShape =
    super::ordnance::OrdnanceCollisionShape {
        horizontal_radius: 107_824,
        lower_extent: -99_789,
        upper_extent: 56_498,
    };

/// Object-loop implementation for `Behavior::Debris`. This is a free
/// function rather than a `Sim` method because the ascending object loop
/// already holds the object-arena borrow; terrain access, the master RNG,
/// the collision snapshot/type profiles, and the deferred effect-spawn and
/// damage queues are independent split borrows whose mutation/draw/queue
/// ordering is part of the oracle behavior.
#[allow(clippy::too_many_arguments)]
pub(super) fn tick_debris_object(
    debris: &mut crate::object::Object,
    debris_index: u32,
    flight: &Option<FlightServices>,
    master_rng: &mut u32,
    smoke_spawns: &mut Vec<(u32, crate::object::Object)>,
    // Live victim rows captured at this slot's turn inside the ascending
    // pass - the `0044fccd` scan reads current flag/position lanes, not the
    // pre-phase collision snapshot.
    neighbor_rows: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ordnance_type_profiles: &std::collections::HashMap<u32, CollisionProfile>,
    ordnance_owners: &std::collections::HashMap<u64, u32>,
    xsort_entries: &[(u32, u32)],
    xsort_ranks: &std::collections::HashMap<u32, u32>,
    projectile_hits: &mut Vec<(
        u32,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        crate::object::Behavior,
        i64,
        i64,
        i64,
        i64,
        u32,
    )>,
) {
    // TOSS `00438823`: yaw and roll both integrate the same
    // constructor-owned angular-spin lane. The hard age test
    // and object scan exist only on even ages; gravity and
    // position integration run every tick.
    debris.age += 1;
    let angular_step = debris.rotor as u32;
    debris.yaw = debris.yaw.wrapping_add(angular_step);
    debris.roll = debris.roll.wrapping_add(angular_step);
    if debris.age & 1 == 0 && debris.age > DEBRIS_AGE_CAP {
        debris.retire_kill_self();
    }
    // TOSS `0043885b`: on even ages at or below the cap the neighbor scan
    // `0044fccd` runs at the stored (pre-integration) position before the
    // ballistic branch. A hit equal to the owner-link lane is ignored; on a
    // real hit the stored position backs up one velocity step, selector
    // `004a86a0` builds the type-8 effect through the positional-sound spawn
    // tail, and `004aa0fd` retires the debris while damaging the victim by
    // the debris hitpoint payload.
    if debris.age & 1 == 0 && debris.age <= DEBRIS_AGE_CAP && debris.has_live_flags_byte() {
        // DAT_0048ad80 owner lane installed by 004386d1: the parent object
        // index the fragment burst from, ignored as a scan victim.
        let owner_link = ordnance_owners
            .get(&object_key(debris_index, debris.generation))
            .map(|owner| i64::from(*owner))
            .unwrap_or(-1);
        // The scan is seeded by this slot's possibly-stale DAT_0044dba8 rank
        // and returns only its first hit; the owner-link comparison happens
        // after the scan exactly like the oracle's post-return test, so an
        // owner first-hit suppresses the response without rescanning.
        let subject_rank_seed = xsort_ranks.get(&debris_index).copied().unwrap_or(0);
        let scan_hit = super::ordnance::neighbor_scan_first_hit(
            neighbor_rows,
            Some(ordnance_type_profiles),
            xsort_entries,
            subject_rank_seed,
            debris_index,
            debris.x,
            debris.z,
            debris.alt,
            super::ordnance::PROJECTILE_RADIUS,
            DEBRIS_COLLISION_SHAPE,
        );
        if let Some((target_index, hit_x, hit_z, hit_alt, _hit_behavior, _hit_flags)) = scan_hit
        {
            if target_index as i64 == owner_link {
                // Owner first-hit: ignored for this tick; the ballistic
                // branch below still runs.
            } else {
            debris.x = wrapped_position_add(debris.x, debris.vx.wrapping_neg());
            debris.z = wrapped_position_add(debris.z, debris.vz.wrapping_neg());
            debris.alt = wrapped_position_add(debris.alt, debris.vy.wrapping_neg());
            // 004a86a0 enters the common spawn tail whose positional-sound
            // helper unconditionally consumes one master-RNG value for pitch
            // variation before object allocation.
            let _sound_pitch_bits = cg_mission::ai::advance_oracle_rng_at(
                master_rng,
                0x0040_db6f,
            );
            smoke_spawns.push((debris_index, crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Effect,
                unit: None,
                // The common constructor copies the source object's stored
                // position - already backed up one velocity step above.
                x: debris.x,
                z: debris.z,
                alt: debris.alt,
                flags: crate::weapons::EffectKind::DirtHit.to_object_flags(),
                damage: 0,
                hull: crate::weapons::EffectKind::DirtHit.hit_points(),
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
            }));
            let payload = debris.hull;
            let (debris_vx, debris_vy, debris_vz) = (debris.vx, debris.vy, debris.vz);
            let (impact_x, impact_z, impact_alt) = (debris.x, debris.z, debris.alt);
            // 004aa0ba clears the flags byte at the END of the debris's own
            // turn - after the queued 004a86a0 effect has claimed its slot
            // while the byte was still set, so the effect can never claim
            // the emitter's own slot. `alive = false` marks the pending
            // retire; the byte clear lands in the post-drain tail below.
            debris.alive = false;
            projectile_hits.push((
                target_index,
                hit_x,
                hit_z,
                hit_alt,
                payload,
                debris_vx,
                debris_vy,
                debris_vz,
                crate::object::Behavior::Debris,
                impact_x,
                impact_z,
                impact_alt,
                owner_link,
                debris_index,
            ));
            return;
            }
        }
    }
    if debris.has_live_flags_byte() {
        debris.vy += DEBRIS_GRAVITY;
        // TOSS advances pitch by the post-gravity fall rate every airborne
        // tick - including the impact tick, so the lane's residue already
        // carries the last step when the 004a86b6 effect inherits it.
        debris.pitch = debris.pitch.wrapping_sub(debris.vy as u32);
        let new_x = wrapped_position_add(debris.x, debris.vx);
        let new_z = wrapped_position_add(debris.z, debris.vz);
        let new_alt = wrapped_position_add(debris.alt, debris.vy);
        let ground = flight
            .as_ref()
            .map(|services| (services.terrain_height)(new_x as i32, new_z as i32) as i64);
        if ground.map(|ground_height| new_alt <= ground_height).unwrap_or(false) {
            // 004a86b6 selects fixed type-8 impact effect;
            // its spawn tail consumes the one positional-
            // sound master-RNG draw before allocation.
            let _sound_pitch_bits = cg_mission::ai::advance_oracle_rng(master_rng);
            smoke_spawns.push((debris_index, crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Effect,
                unit: None,
                // The common constructor copies the source
                // object's stored parallel-array position.
                // TOSS has not committed the new position on
                // its terrain-impact branch, so this is the
                // pre-impact debris position.
                x: debris.x,
                z: debris.z,
                alt: debris.alt,
                flags: crate::weapons::EffectKind::DirtHit.to_object_flags(),
                damage: 0,
                hull: crate::weapons::EffectKind::DirtHit.hit_points(),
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
            }));
            // Same 004aa0ba end-of-turn ordering as the scan-hit arm:
            // pending retire, byte cleared after the queued effect's claim.
            debris.alive = false;
        } else {
            debris.x = new_x;
            debris.z = new_z;
            debris.alt = new_alt;
        }
    }
}
