use super::*;

/// Object-loop implementation for `Behavior::Effect`. This is a free
/// function rather than a `Sim` method because the ascending object loop
/// already holds the object-arena borrow; all other inputs are split borrows
/// or deferred output queues whose ordering is part of the oracle behavior.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn tick_effect_object(
    object: &mut crate::object::Object,
    object_index: u32,
    ordnance_owners: &std::collections::HashMap<u64, u32>,
    tick: i64,
    wind_x: i32,
    flight: &Option<FlightServices>,
    land_effect_kind: crate::weapons::EffectKind,
    master_rng: &mut u32,
    blast_pulses: &mut Vec<(u32, i64, i64, i64, i64, CollisionProfile, i64)>,
    smoke_spawns: &mut Vec<(u32, crate::object::Object)>,
    owned_effect_spawns: &mut Vec<(crate::object::Object, i64, u32)>,
    positional_sounds: &mut Vec<PositionalSoundEvent>,
    effect_frame_lane: &mut std::collections::BTreeMap<u32, i32>,
    effect_role_lane: &mut std::collections::BTreeMap<u32, i64>,
    fire_life_lane: &mut std::collections::BTreeMap<u32, i64>,
) {
    object.age += 1;
    // Oracle effect constructors maintain ownership through the parallel
    // owner-link lane rather than the flat object record. Propagating the
    // current effect's owner is especially important for the multi-stage
    // artillery controller -> inbound round -> damaging blast chain.
    let effect_owner = ordnance_owners
        .get(&object_key(object_index, object.generation))
        .copied()
        .map(i64::from)
        .unwrap_or(-1);
    // Role markers newer than the smoke-child/artillery sites live in
    // `effect_role_lane` so `rotor` can carry the oracle's residue spin
    // lane verbatim; constructors that still tag `rotor` dispatch by
    // fallback.
    let role = effect_role_lane.get(&object_index).copied().unwrap_or(object.rotor);
    match role {
        EFFECT_ROLE_FIRE => {
            // Persistent FIRE tick 004a9dfe: the 0049cd80 countdown
            // drops by four on the phased cadence tick
            // `(tick+1) ^ slot & 3 == 0`; a nonpositive result clears
            // flags/activity. While alive the activity byte is exactly
            // 10 - min(life>>4,6), then the 00492d80 frame advances
            // modulo template +0xaf (4 for stock FIRE).
            if ((tick as u32).wrapping_add(1) ^ object_index) & 3 == 0 {
                let life_remaining =
                    fire_life_lane.get(&object_index).copied().unwrap_or(0) - 4;
                if life_remaining <= 0 {
                    object.flags = 0;
                    object.damage = 0;
                    object.retire_kill_self();
                    fire_life_lane.remove(&object_index);
                    effect_role_lane.remove(&object_index);
                } else {
                    fire_life_lane.insert(object_index, life_remaining);
                    object.damage = 10 - (life_remaining >> 4).min(6);
                    let flipbook_frame =
                        effect_frame_lane.get(&object_index).copied().unwrap_or(0);
                    effect_frame_lane.insert(
                        object_index,
                        if flipbook_frame + 1 >= 4 {
                            0
                        } else {
                            flipbook_frame + 1
                        },
                    );
                }
            }
        }
        EFFECT_ROLE_ARTILLERY_SPAWNER => {
            // Oracle area-effect spawner tick 004acae3. The
            // recurrence countdown decrements every tick;
            // while it is positive nothing happens. On expiry
            // the recurrence-count lane decrements first and
            // the parent dies with no further round when that
            // lane reaches zero. Otherwise the countdown
            // reloads with 4..67 (`(draw & 0x3f) + 4`), two
            // sign-folded square-scatter draws perturb the
            // original impact centre, the terrain height is
            // sampled, and child constructor 004acc1c
            // installs an invisible inbound round.
            object.vx -= 1;
            if object.vx <= 0 {
                object.vz -= 1;
                if object.vz <= 0 {
                    object.retire_kill_self();
                    object.flags = 0;
                } else {
                    object.vx = 4 + i64::from(cg_mission::ai::advance_oracle_rng(master_rng) & 63);
                    let scatter_x = artillery_scatter_perturb(cg_mission::ai::advance_oracle_rng(master_rng));
                    let scatter_z = artillery_scatter_perturb(cg_mission::ai::advance_oracle_rng(master_rng));
                    let spawn_x = wrapped_position_add(object.x, scatter_x);
                    let spawn_z = wrapped_position_add(object.z, scatter_z);
                    let terrain_alt = flight
                        .as_ref()
                        .map(|services| {
                            (services.terrain_height)(spawn_x as i32, spawn_z as i32) as i64
                        })
                        .unwrap_or(object.alt);
                    // Child constructor 004acc1c draws once
                    // for the whistle gate before object
                    // setup: when the low bit is clear the
                    // inbound whistle plays as a positional
                    // one-shot at the impact point (sound
                    // 0x13 ARTIL.WAV, class 2). The whistle
                    // enters through helper 0040db7e, the
                    // no-pitch-variance entry, so it consumes
                    // no further master-RNG draws.
                    let whistle_bits = cg_mission::ai::advance_oracle_rng(master_rng);
                    if whistle_bits & 1 == 0 {
                        positional_sounds.push(PositionalSoundEvent {
                            spec: ARTILLERY_WHISTLE_SOUND,
                            x: spawn_x,
                            z: spawn_z,
                            alt: terrain_alt,
                            source: None,
                        });
                    }
                    owned_effect_spawns.push((crate::object::Object {
                        generation: 0,
                        alive: true,
                        behavior: crate::object::Behavior::Effect,
                        unit: None,
                        x: spawn_x,
                        z: spawn_z,
                        alt: terrain_alt,
                        flags: 1,
                        damage: 0,
                        hull: object.hull,
                        age: 0,
                        vx: ARTILLERY_INBOUND_TICKS,
                        vz: 0,
                        vy: 0,
                        pitch: 0,
                        yaw: 0,
                        roll: 0,
                        rotor: EFFECT_ROLE_ARTILLERY_ROUND,
                        blast_radius: BLAST_RADIUS,
                        dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                    }, effect_owner, object_index));
                }
            }
        }
        EFFECT_ROLE_ARTILLERY_ROUND => {
            // Oracle inbound-round tick 004acbab: the child
            // is invisible while its 0x82-tick fall countdown
            // runs. On expiry the common land/water explosion
            // entry 004a863a probes the terrain character at
            // the impact point, plays the positional
            // explosion report (land: sound 6 class 0; water:
            // sound 4 class 2 - the helper consumes one
            // master-RNG pitch draw at entry either way) and
            // spawns the visible blast.
            object.vx -= 1;
            if object.vx <= 0 {
                let water = flight
                    .as_ref()
                    .and_then(|services| services.terrain_character.as_ref())
                    .map(|terrain_probe| {
                        terrain_probe(object.x as i32, object.z as i32) >= 240
                    })
                    .unwrap_or(false);
                let kind = if water {
                    crate::weapons::EffectKind::WetBoom
                } else {
                    land_effect_kind
                };
                let _explosion_pitch_bits = cg_mission::ai::advance_oracle_rng(master_rng);
                positional_sounds.push(PositionalSoundEvent {
                    spec: if water { WATER_EXPLOSION_SOUND } else { LAND_EXPLOSION_SOUND },
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    source: None,
                });
                owned_effect_spawns.push((crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior: crate::object::Behavior::Effect,
                    unit: None,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    flags: kind.to_object_flags() | 1,
                    damage: 1,
                    hull: object.hull,
                    age: 0,
                    vx: 0,
                    vz: 0,
                    vy: 0,
                    pitch: 0,
                    yaw: 0,
                    roll: 0,
                    rotor: 0,
                    blast_radius: object.blast_radius,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                }, effect_owner, object_index));
                object.retire_kill_self();
                object.flags = 0;
            }
        }
        EFFECT_ROLE_SMOKE_EMITTER => {
            // Invisible emitter 004a88d2: children at ages
            // 32..448 in 32-tick steps (exactly fourteen),
            // retirement at age 480.
            if object.age & 31 == 0 && object.age <= 448 {
                let roll_bits = cg_mission::ai::advance_oracle_rng(master_rng);
                // Child ctor 004a8993: x/z/alt come from the emitter's
                // stashed position and roll is the post-advance shared-RNG
                // state; attitude, hp, the 00488d80 spin lane, and the
                // velocity lanes stay previous-occupant residue (applied by
                // `prepare_queued_effect`).
                smoke_spawns.push((object_index, crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior: crate::object::Behavior::Effect,
                    unit: None,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    flags: crate::weapons::EffectKind::Smoke.to_object_flags(),
                    damage: 0,
                    hull: 0,
                    age: 0,
                    vx: 0,
                    vz: 0,
                    vy: 0,
                    pitch: 0,
                    yaw: 0,
                    roll: roll_bits,
                    rotor: 0,
                    blast_radius: SMOKE_CHILD_INITIAL_SCALE,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                }));
            }
            if object.age >= 480 {
                object.retire_kill_self();
            }
        }
        EFFECT_ROLE_SMOKE_CHILD => {
            // Custom smoke-child tick 004a8a4f: exact scale
            // growth and vertical rise every simulation tick, with the
            // same `0x1555 + wind_x` drift added to both horizontal
            // axes. `blast_radius` carries scale for this internal
            // non-blast object; the frame counter lives in the shared
            // 00492d80 lane (effect_frame_lane) on a phased `^slot & 0xf`
            // cadence.
            object.blast_radius += SMOKE_CHILD_SCALE_STEP;
            object.alt = wrapped_position_add(object.alt, SMOKE_CHILD_RISE_STEP);
            let drift = i64::from(wind_x) + 5461;
            object.x = wrapped_position_add(object.x, drift);
            object.z = wrapped_position_add(object.z, drift);
            if ((tick as u32).wrapping_add(1) ^ object_index) & 15 == 0 {
                let flipbook_frame =
                    effect_frame_lane.get(&object_index).copied().unwrap_or(0) + 1;
                if flipbook_frame >= crate::weapons::EffectKind::Smoke.flipbook_frames() as i32 {
                    object.retire_kill_self();
                } else {
                    effect_frame_lane.insert(object_index, flipbook_frame);
                }
            }
        }
        _ => {
            // Oracle BOOM countdown recurrence. Construction
            // zeroes the countdown, so the first pulse/frame
            // advance is immediate at object age 1. The final
            // pulse scan happens before that same increment
            // deactivates the object.
            if let Some(kind) = crate::weapons::EffectKind::from_object_flags(object.flags) {
                // The oracle BOOM body keeps its current flipbook frame in
                // the shared DAT_00492d80 lane; the write outlives the
                // object as slot residue.
                effect_frame_lane.insert(object_index, kind.frame_at(object.age) as i32);
                let rate = kind.flipbook_rate();
                if object.damage != 0
                    && object.blast_radius > 0
                    && (object.age - 1) % rate == 0
                {
                    // `hull` is the installed template hitpoint
                    // payload for blast-capable explosions. The scan
                    // geometry is the oracle cylinder test - byte-extracted
                    // type-record radii/extents for the explosion type, not
                    // the legacy radius stand-in.
                    blast_pulses.push((
                        object_index,
                        object.x,
                        object.z,
                        object.alt,
                        object.hull,
                        effect_collision_profile(kind),
                        ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    ));
                }
                // BOOM construction zeroes both countdown and
                // frame, so the byte recurrence is exactly a
                // function of age for every object this spawn
                // interface can create: first advance at age
                // 1, subsequent advances every rate ticks,
                // and flag-clearing at the frame count. Keep
                // the compact representation in age rather
                // than stealing TRAIL's velocity lanes.
                if object.age >= kind.ttl() {
                    object.flags = 0;
                    object.retire_kill_self();
                }
            }
        }
    }
}

impl Sim {
    /// Post-object-loop deferred insertion phase for smoke/effect objects and
    /// positional sound events whose oracle ordering remains outside the scan.
    /// Player-fired ordnance is not part of this queue: its constructors run
    /// at the player object's ascending-scan position. Each queued spawn
    /// carries its emitting object's slot: in the oracle the constructor
    /// runs inside the emitter's behavior call, so a child claiming a higher
    /// slot receives its first behavior tick later in the same ascending
    /// pass. `run_death_constructor_visibility` reproduces that catch-up.
    #[allow(clippy::type_complexity)]
    /// Claim a dynamic slot for an Effect-behavior object and reset the
    /// per-slot effect lanes. The oracle's common constructor tail stores
    /// zero to the flipbook frame/life lanes, and a reused slot must not
    /// inherit the previous occupant's role tag - constructors that carry
    /// a custom role re-insert it into `effect_role_lane` explicitly.
    /// Without this, an artillery spawner or inbound round landing on a
    /// slot last held by a smoke emitter or fire misdispatches to that
    /// stale role and silently never fires.
    pub(in crate::sim) fn try_spawn_effect_object(
        &mut self,
        object: crate::object::Object,
    ) -> Option<ObjectId> {
        let id = self.objects.try_spawn(object)?;
        self.effect_role_lane.remove(&id.index);
        self.fire_life_lane.remove(&id.index);
        self.effect_frame_lane.remove(&id.index);
        Some(id)
    }

    pub(in crate::sim) fn insert_deferred_ordnance_and_effects(
        &mut self,
        smoke_spawns: Vec<(u32, crate::object::Object)>,
        owned_effect_spawns: Vec<(crate::object::Object, i64, u32)>,
        scan_point_ctors: Vec<(u32, ScanPointCtor)>,
        positional_sounds: Vec<PositionalSoundEvent>,
    ) {
        let mut constructed: Vec<(u32, u32)> = Vec::new();
        for (emitter_index, smoke_object) in smoke_spawns {
            let effect_object = self.prepare_queued_effect(smoke_object);
            let kind = crate::weapons::EffectKind::from_object_flags(effect_object.flags);
            if let Some(id) = self.try_spawn_effect_object(effect_object) {
                if kind == Some(crate::weapons::EffectKind::DirtHit)
                    || kind == Some(crate::weapons::EffectKind::Smoke)
                {
                    self.effect_frame_lane.insert(id.index, 0);
                }
                if kind == Some(crate::weapons::EffectKind::Smoke) {
                    self.effect_role_lane.insert(id.index, EFFECT_ROLE_SMOKE_CHILD);
                }
                constructed.push((emitter_index, id.index));
            }
        }
        for (effect_object, owner, emitter_index) in owned_effect_spawns {
            let kind = crate::weapons::EffectKind::from_object_flags(effect_object.flags);
            if let Some(id) = self.try_spawn_effect_object(effect_object) {
                if kind == Some(crate::weapons::EffectKind::DirtHit) {
                    self.effect_frame_lane.insert(id.index, 0);
                }
                if owner >= 0 {
                    self.ordnance_owners
                        .insert(object_key(id.index, id.generation), owner as u32);
                }
                constructed.push((emitter_index, id.index));
            }
        }
        for (emitter_index, scan_point_ctor) in scan_point_ctors {
            let before_stamps = self.constructor_slot_stamps();
            self.run_scan_point_ctor(scan_point_ctor);
            let after_stamps = self.constructor_slot_stamps();
            constructed.extend(
                Self::newly_constructed_slots(&before_stamps, &after_stamps)
                    .into_iter()
                    .map(|slot| (emitter_index, slot)),
            );
        }
        self.run_death_constructor_visibility(constructed);
        self.positional_sound_events.extend(positional_sounds);
    }

    /// Insert the smoke/effect constructors queued by one emitting object's
    /// behavior call while the ascending scan is still at that object's slot.
    /// In the oracle the constructor runs inside the behavior call, so the
    /// slot it claims reflects occupancy at this scan position - a slot
    /// freed by a higher-slot death later in this same pass is not yet
    /// available. Children landing on higher slots are reached by the scan
    /// itself later in the pass, so no catch-up is applied here.
    pub(in crate::sim) fn insert_scan_point_effect_spawns(
        &mut self,
        emitter_index: u32,
        smoke_spawns: &mut Vec<(u32, crate::object::Object)>,
        owned_effect_spawns: &mut Vec<(crate::object::Object, i64, u32)>,
        scan_point_ctors: &mut Vec<(u32, ScanPointCtor)>,
    ) {
        let mut smoke_index = 0;
        while smoke_index < smoke_spawns.len() {
            if smoke_spawns[smoke_index].0 == emitter_index {
                let (_, smoke_object) = smoke_spawns.remove(smoke_index);
                let effect_object = self.prepare_queued_effect(smoke_object);
                let kind = crate::weapons::EffectKind::from_object_flags(effect_object.flags);
                if let Some(id) = self.try_spawn_effect_object(effect_object) {
                    // The `004a86a0` common tail stores zero to the flipbook
                    // lane `00492d80`; without the insert the slot would
                    // keep the previous occupant's frame residue.
                    if kind == Some(crate::weapons::EffectKind::DirtHit)
                        || kind == Some(crate::weapons::EffectKind::Smoke)
                    {
                        self.effect_frame_lane.insert(id.index, 0);
                    }
                    if kind == Some(crate::weapons::EffectKind::Smoke) {
                        self.effect_role_lane.insert(id.index, EFFECT_ROLE_SMOKE_CHILD);
                    }
                }
            } else {
                smoke_index += 1;
            }
        }
        let mut spawn_index = 0;
        while spawn_index < owned_effect_spawns.len() {
            if owned_effect_spawns[spawn_index].2 == emitter_index {
                let (effect_object, owner, _) = owned_effect_spawns.remove(spawn_index);
                let kind = crate::weapons::EffectKind::from_object_flags(effect_object.flags);
                if let Some(id) = self.try_spawn_effect_object(effect_object) {
                    if kind == Some(crate::weapons::EffectKind::DirtHit) {
                        self.effect_frame_lane.insert(id.index, 0);
                    }
                    if owner >= 0 {
                        self.ordnance_owners
                            .insert(object_key(id.index, id.generation), owner as u32);
                    }
                }
            } else {
                spawn_index += 1;
            }
        }
        // The dying ordnance object's queued death-path constructors run
        // last: inside the oracle body the burst (`004a90fd`) and typed
        // effect (`004a9163`) follow the trail-puff emit, so they claim
        // slots after it at this same scan position. Children landing on
        // higher slots are ticked by the ascending pass itself.
        let mut ctor_index = 0;
        while ctor_index < scan_point_ctors.len() {
            if scan_point_ctors[ctor_index].0 == emitter_index {
                let (_, scan_point_ctor) = scan_point_ctors.remove(ctor_index);
                self.run_scan_point_ctor(scan_point_ctor);
            } else {
                ctor_index += 1;
            }
        }
    }

    /// Run one queued death-path constructor at the emitting object's scan
    /// point - the ordering position the oracle gives these calls inside
    /// the dying object's behavior body.
    fn run_scan_point_ctor(&mut self, scan_point_ctor: ScanPointCtor) {
        match scan_point_ctor {
            ScanPointCtor::DebrisBurst {
                x,
                z,
                alt,
                vx,
                vy,
                vz,
                parent,
            } => self.spawn_debris_burst(
                super::super::destruction::AIRBORNE_DEATH_FIRST_DEBRIS,
                x,
                z,
                alt,
                vx,
                vy,
                vz,
                Some(parent),
            ),
            ScanPointCtor::TypedEffect {
                kind,
                x,
                z,
                alt,
                damaging,
                owner,
            } => self.spawn_effect_object_with_owner(kind, x, z, alt, damaging, owner),
            ScanPointCtor::LandExplosion {
                hell,
                x,
                z,
                alt,
                owner,
            } => {
                let kind = if hell {
                    crate::weapons::EffectKind::NukeBoom
                } else {
                    crate::weapons::EffectKind::land_for_theater(self.player_theater)
                };
                self.spawn_effect_object_with_owner(kind, x, z, alt, hell, owner);
            }
        }
    }

    /// Apply the residue a queued effect constructor leaves unwritten.
    /// Trail-puff constructor 004a87d8 never stores to the hp lane - the
    /// claimed slot keeps the previous occupant's residue. The `004a86a0`
    /// impact selector enters the common `004a86dc`/`004a863a` spawn tail,
    /// which leaves pitch, yaw, the `00488d80` spin lane, and the velocity
    /// lanes unwritten as well (roll and the flipbook lanes are stored
    /// zero). The residue source is the object in the slot the vacancy
    /// scan is about to claim.
    fn prepare_queued_effect(
        &self,
        mut effect_object: crate::object::Object,
    ) -> crate::object::Object {
        let previous = self
            .objects
            .first_dynamic_vacancy()
            .and_then(|vacancy| self.objects.get_index(vacancy).cloned());
        match crate::weapons::EffectKind::from_object_flags(effect_object.flags) {
            Some(crate::weapons::EffectKind::SmokeTrail) => {
                if let Some(previous) = previous {
                    effect_object.hull = previous.hull;
                }
            }
            Some(crate::weapons::EffectKind::Smoke) => {
                // 004a8993 (emitter smoke child) leaves attitude, the
                // 00488d80 spin lane, the velocity lanes, and hp unwritten
                // - previous-occupant residue.
                if let Some(previous) = previous {
                    effect_object.pitch = previous.pitch;
                    effect_object.yaw = previous.yaw;
                    effect_object.rotor = previous.rotor;
                    effect_object.vx = previous.vx;
                    effect_object.vz = previous.vz;
                    effect_object.vy = previous.vy;
                    effect_object.hull = previous.hull;
                }
            }
            Some(crate::weapons::EffectKind::DirtHit) => {
                if let Some(previous) = previous {
                    effect_object.pitch = previous.pitch;
                    effect_object.yaw = previous.yaw;
                    effect_object.rotor = previous.rotor;
                    effect_object.vx = previous.vx;
                    effect_object.vz = previous.vz;
                    effect_object.vy = previous.vy;
                }
            }
            _ => {}
        }
        effect_object
    }
}
