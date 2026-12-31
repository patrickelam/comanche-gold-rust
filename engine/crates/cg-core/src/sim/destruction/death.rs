use super::*;
use crate::object::object_flags;

impl Sim {
    #[allow(clippy::too_many_lines)]
    pub(in crate::sim) fn update_destruction_object(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        state: &mut DestructionState,
        events: &mut Vec<DeathEvent>,
    ) {
        let terrain_altitude = self.terrain_height_at(object.x, object.z);
        let water = self.terrain_is_water(object.x, object.z);
        let object_tick = self.tick + 1;

        // The animated-structure verbs execute their velocity/animation
        // prologue every tick before testing hitpoints.
        Self::tick_structure_prologue(object, state, object_tick);
        if state.phase == DeathPhase::Live && object.hull > 0 {
            if state.structure_verb == StructureMoveVerb::Towr {
                // DAT_00466580 is outside the current cg-core object
                // interface. With that oracle byte nonzero, control bit 0x08
                // suppresses the living part/sound byte; otherwise type+0xb2
                // would be copied. The sound-volume byte is not yet bound,
                // so only the byte-exact suppression is representable here.
                if state.move_control & (1 << 3) != 0 {
                    state.activity_byte = 0;
                }
            }
            return;
        }

        // Oracle NULL `004386b1` zeroes the velocity lanes and the 00488d80
        // spin lane, then returns: it performs no hitpoint test, death
        // transition, integration, or RNG. An inert-wreck verb object
        // therefore keeps whatever hitpoints damage leaves behind and never
        // enters the collapse paths below.
        if state.structure_verb == StructureMoveVerb::Null {
            object.vx = 0;
            object.vz = 0;
            object.vy = 0;
            object.rotor = 0;
            object.dynamics.yaw_rate = 0;
            return;
        }

        // Player helicopters run caseD, which owns its own hull<=0 sequence:
        // the dead airframe keeps integrating under caseD until terrain
        // contact morphs it through FALL to the inert-wreck verb. The
        // structure-death transition (flag clear + kill bookkeeping +
        // retemplate) is never invoked for them in the oracle. Player ground
        // vehicles have no caseD airborne wreck sequence, so they use the
        // authentic VehicleTransition death lane below.
        let player_helicopter =
            self.is_player_slot(index) && object.behavior == crate::object::Behavior::Helicopter;
        if state.phase == DeathPhase::Live && object.hull <= 0 && !player_helicopter {
            // Preserve the victim's pre-death team/priority byte for oracle
            // kill accounting. Death control then clears those scanner bits
            // with `and byte [object_flags],0x1f`; dead-template replacement
            // may subsequently install that replacement type's own byte.
            state.scoring_flags = object.flags;
            object.flags &= !object_flags::SCAN_IDENTITY;
            if state.structure_verb == StructureMoveVerb::Tips {
                state.phase = DeathPhase::TipsCountdown;
                return;
            }
            match state.current_family {
                MoveFamily::Fuel => {
                    state.phase = DeathPhase::FuelCountdown;
                }
                MoveFamily::Bust => {
                    // BUST kill credit is deliberately delayed until the
                    // collapse countdown reaches exactly -10. Weapon damage
                    // has already forced the countdown cell to 1; direct
                    // hull/KILL writes leave it unchanged and can skip the
                    // zero-count event, as in the oracle.
                    state.phase = DeathPhase::BustCountdown;
                }
                MoveFamily::Funs => {
                    state.phase = DeathPhase::FunsCountdown;
                }
                MoveFamily::Drop => {
                    // DROP bridge span (`0045ecbf`): first fatal tick does
                    // once-only kill bookkeeping and an air explosion, then
                    // the object itself integrates as a falling span. There
                    // is no adjacent dead-template retemplate for BRIDGE2.
                    self.kill_bookkeeping_once(object, state);
                    events.push(DeathEvent::AirExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    state.phase = DeathPhase::DropFalling;
                    state.death_count = 0;
                }
                MoveFamily::Coll => {
                    state.phase = DeathPhase::CollCountdown;
                }
                MoveFamily::Towr => {
                    state.phase = DeathPhase::TowerCountdown;
                }
                MoveFamily::GroundVehicle => {
                    // First death tick, byte-decoded vehicle body: kill
                    // bookkeeping, in-place +0x100 type advance, ten debris,
                    // explosion. Activation of the dead template waits for
                    // death count 30 and is handled on later ticks.
                    self.kill_bookkeeping_once(object, state);
                    // The live vehicle's engine binding dies with the live
                    // type. The wreck may remain allocator-alive for its
                    // dead-template transition, so the positional scanner's
                    // object.alive gate alone cannot end TANK.WAV here.
                    self.object_sound_loops
                        .remove(&object_key(index, object.generation));
                    Self::retemplate_dead_visual(object, state);
                    events.push(DeathEvent::Debris {
                        count: VEHICLE_DEATH_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::TerrainExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    state.phase = DeathPhase::VehicleTransition;
                    state.death_count = 0;
                    return;
                }
                MoveFamily::Aircraft
                    if !self.is_player_slot(index)
                        && object.dynamics.ground_contact_prev
                        && self
                            .helicopter_ai
                            .get(&object_key(index, object.generation))
                            .is_some_and(|ai_state| {
                                ai_state.move_verb == aircraft::AircraftMoveVerb::Airp
                            }) =>
                {
                    // AIRP contact death 0x45cf4a..0x45cfb8: persistent
                    // fire (0x4a9cd0, ebx=0xd), smoke emitter (0x4a88d2),
                    // kill classify (0x43a7c8), the adjacent +0x100
                    // dead-type retemplate with its flag/hp/collision lane
                    // copies, the 0x466d80 activity byte cleared, twelve
                    // CHUNK constructors (0x4386d1, ebx=0xc), and the
                    // 0x4a863a terrain-explosion tail-call.
                    events.push(DeathEvent::PersistentFire {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    events.push(DeathEvent::SmokeEmitter {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    self.kill_bookkeeping_once(object, state);
                    state.activity_byte = 0;
                    if !Self::activate_dead_template(object, state) {
                        events.push(DeathEvent::RetireFlags { index });
                    }
                    state.phase = DeathPhase::PersistentWreck;
                    events.push(DeathEvent::Debris {
                        count: AIRP_GROUND_DEATH_CHUNKS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::TerrainExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    state.death_count = 0;
                    return;
                }
                MoveFamily::Aircraft
                    if !self.is_player_slot(index)
                        && object.dynamics.ground_contact_prev
                        && self
                            .helicopter_ai
                            .get(&object_key(index, object.generation))
                            .is_some_and(|ai_state| {
                                ai_state.move_verb == aircraft::AircraftMoveVerb::Airp
                            }) =>
                {
                    // AIRP contact death 0x45cf4a..0x45cfb8: persistent
                    // fire (0x4a9cd0, ebx=0xd), smoke emitter (0x4a88d2),
                    // kill classify (0x43a7c8), the adjacent +0x100
                    // dead-type retemplate with its flag/hp/collision lane
                    // copies, the 0x466d80 activity byte cleared, twelve
                    // CHUNK constructors (0x4386d1, ebx=0xc), and the
                    // 0x4a863a terrain-explosion tail-call.
                    events.push(DeathEvent::PersistentFire {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    events.push(DeathEvent::SmokeEmitter {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    self.kill_bookkeeping_once(object, state);
                    state.activity_byte = 0;
                    if !Self::activate_dead_template(object, state) {
                        events.push(DeathEvent::RetireFlags { index });
                    }
                    state.phase = DeathPhase::PersistentWreck;
                    events.push(DeathEvent::Debris {
                        count: AIRP_GROUND_DEATH_CHUNKS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::TerrainExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    state.death_count = 0;
                    return;
                }
                MoveFamily::Aircraft if object.airborne() => {
                    // Airborne aircraft death: once-only kill bookkeeping and
                    // the FALL morph. The five-CHUNK burst lives inside the
                    // guided-missile impact verbs (`mov [42e1f0],5` at
                    // 004a90fd/004a9503/004a98c3) where the fragments inherit
                    // the projectile's kinematics; the HELO death path's own
                    // eight-fragment burst, the type-0xb air explosion, and
                    // the pair of sar-9 attitude kicks (`0x004592ce` leading,
                    // `0x00459300` trailing around the burst and the
                    // `0040db6f` positional report) all belong to the death
                    // turn itself - the FALL verb's first invocation, which
                    // performs no motion integration.
                    self.kill_bookkeeping_once(object, state);
                    if self.active_player_count < 2 {
                        // NPC aircraft wreck conversion, byte-verified at
                        // 0045b1dd/0045b21a: both the death-turn retemplate
                        // and the later wreck conversion copy fixed type
                        // record 0x0e (`mov ebx,0xe00; add ebx,0x42e204`),
                        // never 0x10 - the 0x10 caseD crash record belongs
                        // to the player path, which never enters this branch
                        // (destruction-spec §3: "the caseD fixed 0x10
                        // transition is not a universal aircraft rule").
                        // The death path also writes `rng & 0xffffff` into
                        // the control record dword and branches on `rng & 1`
                        // for the immediate conversion; that variant split
                        // is byte-open. Adjacent/FALL type searching is not
                        // oracle behavior. Geometry still comes from the
                        // host registration until the fixed record is bound
                        // into cg-core.
                        Self::retemplate_dead_visual(object, state);
                        state.current_type_index = 14;
                    } else {
                        // Multiplayer death marks the slot for the oracle
                        // respawn initializer `00437eac` (entered from the
                        // object death turn when `DAT_0040eb48 >= 2`). The
                        // host re-seats the slot through
                        // `Sim::mp_respawn_player` once the wreck's fate is
                        // decided; until then the object stays marked rather
                        // than silently applying the wrong retemplate.
                        object.flags |= OBJECT_DEAD_FLAG;
                    }
                    state.fall_entry_burst_pending = true;
                    state.current_family = MoveFamily::Fall;
                    object.behavior = crate::object::Behavior::FixedWing;
                    object.flags |= OBJECT_DEAD_FLAG;
                    state.phase = DeathPhase::FallingWreck;
                    state.death_count = 0;
                    return;
                }
                MoveFamily::Aircraft if !self.is_player_slot(index) => {
                    // Grounded NPC helicopter path 0045b21a: fire/emitter
                    // residue, then fixed in-place deadcopt wreck type 0xe.
                    self.kill_bookkeeping_once(object, state);
                    Self::retemplate_dead_visual(object, state);
                    state.current_type_index = 14;
                    events.push(DeathEvent::Fire {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    state.phase = DeathPhase::PersistentWreck;
                    state.death_count = 0;
                    return;
                }
                _ => {
                    // Generic ground branch of object_update_core: kill
                    // bookkeeping, then a 15-tick death timer.
                    self.kill_bookkeeping_once(object, state);
                    state.phase = DeathPhase::GroundTimer;
                    state.death_count = 0;
                }
            }
        }

        match state.phase {
            DeathPhase::GroundTimer => {
                state.death_count += 1;
                if state.death_count >= GROUND_DEATH_TIMER_TICKS {
                    events.push(DeathEvent::Debris {
                        count: GENERIC_GROUND_DEATH_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::TerrainExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    if Self::activate_dead_template(object, state) {
                        state.phase = match state.current_family {
                            MoveFamily::Null => DeathPhase::PersistentWreck,
                            MoveFamily::Fall => DeathPhase::FallingWreck,
                            _ => DeathPhase::Live,
                        };
                    } else {
                        events.push(DeathEvent::RetireFlags { index });
                        object.alive = false;
                    }
                }
            }
            DeathPhase::VehicleTransition => {
                state.death_count += 1;
                if state.death_count >= VEHICLE_DEAD_ACTIVATION_TICKS {
                    // 0045a7f7 increments the count, then exactly 30 first
                    // constructs the independent 004a88d2 smoke emitter while
                    // the parent position is still the wreck origin. The
                    // adjacent dead-template activation follows in the same
                    // branch.
                    events.push(DeathEvent::SmokeEmitter {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    if Self::activate_dead_template(object, state) {
                        state.phase = match state.current_family {
                            MoveFamily::Null => DeathPhase::PersistentWreck,
                            MoveFamily::Fall => DeathPhase::FallingWreck,
                            _ => DeathPhase::Live,
                        };
                    } else {
                        events.push(DeathEvent::RetireFlags { index });
                        object.alive = false;
                    }
                }
            }
            DeathPhase::FallingWreck => {
                // FALL 0045e908 forms the candidate position from stored
                // position plus velocity BEFORE gravity applies, then tests
                // candidate y against the underside-adjusted surface
                // (terrain - type+0x98) sampled at the candidate cell
                // (destruction-spec §7.1).
                let candidate_x = wrapped_position_add(object.x, object.vx);
                let candidate_z = wrapped_position_add(object.z, object.vz);
                let candidate_alt = wrapped_position_add(object.alt, object.vy);
                let candidate_ground = self.terrain_height_at(candidate_x, candidate_z);
                let candidate_water = self.terrain_is_water(candidate_x, candidate_z);
                let surface_altitude = candidate_ground.map(|ground| ground - state.current_collision.lower_extent);
                let surface_contact = surface_altitude.map(|surface| candidate_alt <= surface).unwrap_or(false);
                if !surface_contact {
                    // Airborne: the leading signed sar-9 global-RNG kick goes
                    // directly to roll (site `0x004592ce` on the entry turn,
                    // `0x0045ebdc` on later ticks).
                    let roll_kick =
                        (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9;
                    object.roll = object.roll.wrapping_add(roll_kick as u32);
                    if state.fall_entry_burst_pending {
                        // The FALL entry turn: the death-turn burst itself -
                        // eight fragments, the type-0xb air explosion, and
                        // the trailing `0x00459300` pitch kick - with no
                        // candidate commit and no gravity. The wreck's first
                        // motion integration is the following tick.
                        state.fall_entry_burst_pending = false;
                        events.push(DeathEvent::Debris {
                            count: AIRBORNE_FALL_ENTRY_DEBRIS,
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                            vx: object.vx,
                            vy: object.vy,
                            vz: object.vz,
                            parent: index,
                        });
                        events.push(DeathEvent::AirExplosion {
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                        });
                        events.push(DeathEvent::FallPitchKick { index });
                    } else {
                        // Steady airborne fall: the second sar-9 kick goes to
                        // pitch (`0x0045ebeb`), the candidate is committed,
                        // and gravity then applies to the next tick's
                        // velocity.
                        let pitch_kick =
                            (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9;
                        object.pitch = object.pitch.wrapping_add(pitch_kick as u32);
                        object.x = candidate_x;
                        object.z = candidate_z;
                        object.alt = candidate_alt;
                        object.vy = object.vy.wrapping_add(-1552);
                    }
                    // §7.1: on the object-phase cadence (((tick+1) ^ index)
                    // & 0xf == 0 - the object pass runs while self.tick is
                    // one behind the oracle tick) the airborne fall
                    // tail-calls smoke/flamelet child spawn 004a8993 - a
                    // type-4 child whose construction consumes exactly one
                    // master-RNG draw.
                    if ((self.tick + 1) as u32 ^ index) & 15 == 0 {
                        let roll_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                        let drift_speed = 5_461i32;
                        let drift_x =
                            -crate::flight::fmul31(drift_speed, crate::flight::oracle_sin(roll_bits));
                        let drift_z =
                            -crate::flight::fmul31(drift_speed, crate::flight::oracle_cos(roll_bits));
                        let _ = self.try_spawn_effect_object(crate::object::Object {
                            generation: 0,
                            alive: true,
                            behavior: crate::object::Behavior::Effect,
                            unit: None,
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                            flags: crate::weapons::EffectKind::Smoke.to_object_flags(),
                            damage: 0,
                            hull: crate::weapons::EffectKind::Smoke.hit_points(),
                            age: 0,
                            vx: 0,
                            vz: i64::from(drift_z),
                            vy: i64::from(drift_x),
                            pitch: 0,
                            yaw: 0,
                            roll: roll_bits,
                            rotor: EFFECT_ROLE_SMOKE_CHILD,
                            blast_radius: SMOKE_CHILD_INITIAL_SCALE,
                            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                        });
                    }
                } else if candidate_water {
                    // Water contact (§7.3): no RNG and no explosion. At or
                    // below surface - type+0x9c the wreck goes inert;
                    // otherwise the damped-splash branch caps vertical
                    // velocity and relaxes attitude toward level.
                    let deep_submersion = surface_altitude
                        .map(|surface| candidate_alt <= surface - state.current_collision.upper_extent)
                        .unwrap_or(true);
                    if deep_submersion {
                        state.phase = DeathPhase::SinkingWreck;
                        state.death_count = 0;
                        object.vy = WATER_WRECK_SINK_PER_TICK;
                    } else {
                        object.vy = (((-1552i64) * 3) >> 2) - 2_184;
                        object.pitch =
                            object.pitch.wrapping_sub((object.pitch as i32 >> 7) as u32);
                        object.roll = object.roll.wrapping_sub(
                            ((object.roll as i32)
                                .wrapping_sub(cg_mission::oracle_angle_degree_fraction_signed(1, 4))
                                >> 7) as u32,
                        );
                        object.x = candidate_x;
                        object.z = candidate_z;
                        object.alt = candidate_alt;
                    }
                } else {
                    // Land contact (§7.2): horizontal velocities decay by
                    // their sar-7 fractions, the candidate x/z commit, the
                    // wreck ground-aligns, and y sits on the underside
                    // surface. No attitude kicks draw on a contact tick.
                    object.vx -= object.vx >> 7;
                    object.vz -= object.vz >> 7;
                    object.x = candidate_x;
                    object.z = candidate_z;
                    // 0045e9cf calls the shared ground-align 004a82f1, whose
                    // probes all read the bilinear sampler 0042caf6 - not
                    // the packed-cell reader behind `terrain_height`.
                    let align_probe = self
                        .ground_contact_height
                        .as_deref()
                        .or_else(|| {
                            self.flight.as_ref().map(|services| services.terrain_height.as_ref())
                        });
                    if let Some(terrain_sample) = align_probe {
                        crate::flight::ground_contact_align(object, |sample_x, sample_z| {
                            terrain_sample(sample_x, sample_z)
                        });
                    }
                    object.alt = surface_altitude.unwrap();
                    if state.state_byte != 99 {
                        // Once-only impact burst guarded by marker byte
                        // DAT_004a2d80 = 0x63: twelve debris plus the
                        // 004a863a terrain-dependent crash explosion. The
                        // explosion runs at a y temporarily raised by
                        // type+0x98 (0x45ea01..0x45ea35) - the underside
                        // extent of the dead template.
                        state.state_byte = 99;
                        events.push(DeathEvent::Debris {
                            count: AIRBORNE_DEATH_DEBRIS,
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                            vx: object.vx,
                            vy: object.vy,
                            vz: object.vz,
                            parent: index,
                        });
                        events.push(DeathEvent::TerrainExplosion {
                            x: object.x,
                            z: object.z,
                            alt: object.alt + state.current_collision.lower_extent,
                        });
                    }
                    // The pseudoabs pitch+roll sum selects persistence:
                    // settled hulks go inert and get the fire residue; livelier
                    // wrecks keep the FALL verb and skid onward.
                    let attitude_magnitude =
                        pseudoabs(object.pitch as i32 as i64) + pseudoabs(object.roll as i32 as i64);
                    if attitude_magnitude <= i64::from(cg_mission::oracle_angle_degrees_signed(35)) {
                        events.push(DeathEvent::Fire {
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                        });
                        state.phase = DeathPhase::PersistentWreck;
                        state.death_count = 0;
                    } else {
                        // §7.2 step 4 - the tumble-kick block at
                        // 0x45ea84..0x45eb53: two gravity-scaled attitude
                        // terms built in scratch dwords DAT_004a7dc4/c8 with
                        // the trig multiply primitive (imul high-dword
                        // doubled - the same `fmul31` chain the flight model
                        // documents), then rotated by yaw and advected by the
                        // wind globals DAT_00455c2c/c30. Only horizontal
                        // velocity changes: the wreck keeps the FALL verb and
                        // no phase write occurs, so a lively hulk skids
                        // downhill, alternately contacting and re-entering
                        // the airborne branch on later ticks.
                        //
                        //   scratch_a = fmul31(fmul31(-gravity, cos(roll)),
                        //                      sin(pitch))
                        //   scratch_b = -fmul31(fmul31(-gravity, cos(pitch)),
                        //                       sin(roll))
                        //   vx += fmul31(scratch_a, sin(yaw))
                        //   vz += fmul31(scratch_a, cos(yaw))
                        //   vx += fmul31(scratch_b, cos(yaw)) + wind_x
                        //   vz -= fmul31(scratch_b, sin(yaw)) + wind_z
                        let gravity_per_tick = 1552i32;
                        let pitch_gravity_term = crate::flight::fmul31(
                            crate::flight::fmul31(
                                gravity_per_tick,
                                crate::flight::oracle_cos(object.roll),
                            ),
                            crate::flight::oracle_sin(object.pitch),
                        );
                        let roll_gravity_term = crate::flight::fmul31(
                            crate::flight::fmul31(
                                gravity_per_tick,
                                crate::flight::oracle_cos(object.pitch),
                            ),
                            crate::flight::oracle_sin(object.roll),
                        )
                        .wrapping_neg();
                        object.vx += i64::from(crate::flight::fmul31(
                            pitch_gravity_term,
                            crate::flight::oracle_sin(object.yaw),
                        ));
                        object.vz += i64::from(crate::flight::fmul31(
                            pitch_gravity_term,
                            crate::flight::oracle_cos(object.yaw),
                        ));
                        object.vx += i64::from(
                            crate::flight::fmul31(
                                roll_gravity_term,
                                crate::flight::oracle_cos(object.yaw),
                            )
                            .wrapping_add(self.wind.vector_x),
                        );
                        object.vz -= i64::from(
                            crate::flight::fmul31(
                                roll_gravity_term,
                                crate::flight::oracle_sin(object.yaw),
                            )
                            .wrapping_add(self.wind.vector_z),
                        );
                    }
                }
            }
            DeathPhase::SinkingWreck => {
                // Water impact path: downward velocity caps at -0x888 and the
                // wreck eventually despawns - no persistent water wreck.
                object.vy = object.vy.min(WATER_WRECK_SINK_PER_TICK);
                object.alt = wrapped_position_add(object.alt, WATER_WRECK_SINK_PER_TICK);
                state.death_count += 1;
                let deep_enough = terrain_altitude
                    .map(|ground| object.alt < ground - cg_mission::position_units_for_feet(10))
                    .unwrap_or(false);
                if state.death_count >= 120 || deep_enough {
                    object.retire_kill_self();
                }
            }
            DeathPhase::PersistentWreck => {
                object.vx = 0;
                object.vy = 0;
                object.vz = 0;
                // 004386b1 also zeroes the 00488d80 spin lane every tick;
                // it surfaces as `dynamics.yaw_rate` for unit-carrying
                // wrecks and `rotor` for debris/effects.
                object.rotor = 0;
                object.dynamics.yaw_rate = 0;
                if water {
                    state.phase = DeathPhase::SinkingWreck;
                    state.death_count = 0;
                }
            }
            DeathPhase::FuelCountdown => {
                // FUEL `004389de`: the zero event is gated by the oracle's
                // one-shot byte. It advances the type pointer immediately,
                // while hitpoints and the dead template tick vector activate
                // exactly ninety countdown ticks later.
                state.death_count -= 1;
                if state.death_count == 0 && state.state_byte == 0 {
                    // DAT_004a2d80 is the byte gate preventing a repeated
                    // re-template/burst after later blast damage rewrites
                    // the countdown to one.
                    state.state_byte = 1;
                    self.kill_bookkeeping_once(object, state);
                    Self::retemplate_dead_visual(object, state);
                    events.push(DeathEvent::Debris {
                        count: BUST_DEATH_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::NukeExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                } else if state.death_count == -90 {
                    events.push(DeathEvent::Fire {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    Self::activate_current_template(object, state);
                    state.activity_byte = 0;
                    state.phase = match state.current_family {
                        MoveFamily::Null => DeathPhase::PersistentWreck,
                        MoveFamily::Fall => DeathPhase::FallingWreck,
                        _ => DeathPhase::Live,
                    };
                }
            }
            DeathPhase::BustCountdown => {
                // BUST `00438cb4`: only exactly-zero is the initial burst.
                // There is no kill bookkeeping or re-template there. Exactly
                // -10 installs fire, runs kill bookkeeping and clears flags.
                state.death_count -= 1;
                if state.death_count == 0 {
                    events.push(DeathEvent::Debris {
                        count: BUST_DEATH_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::NukeExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                } else if state.death_count == -10 {
                    events.push(DeathEvent::Fire {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    self.kill_bookkeeping_once(object, state);
                    events.push(DeathEvent::RetireFlags { index });
                    object.alive = false;
                }
            }
            DeathPhase::FunsCountdown => {
                // FUNS `0043a59f`: exactly zero advances the type pointer by
                // one record, emits 25 CHUNK debris and effect slot 9
                // (NUKEBOOM). Exactly -30 activates the adjacent dead
                // template's hitpoints/tick vector rather than despawning.
                state.death_count -= 1;
                if state.death_count == 0 {
                    self.kill_bookkeeping_once(object, state);
                    Self::retemplate_dead_visual(object, state);
                    events.push(DeathEvent::Debris {
                        count: BUST_DEATH_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::NukeExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                } else if state.death_count == -30 {
                    Self::activate_current_template(object, state);
                    state.phase = match state.current_family {
                        MoveFamily::Null => DeathPhase::PersistentWreck,
                        MoveFamily::Fall => DeathPhase::FallingWreck,
                        _ => DeathPhase::Live,
                    };
                }
            }
            DeathPhase::DropFalling | DeathPhase::DropLanded => {
                // DROP `0045ecde`: integrate the released span, gravity in
                // the airborne branch, then terrain contact through the
                // direct cell reader. Contact altitude is ground minus the
                // signed lower extent (type+0x98), so a centre-origin span
                // rests on its underside rather than its origin.
                object.x = wrapped_position_add(object.x, object.vx);
                object.z = wrapped_position_add(object.z, object.vz);
                object.alt = wrapped_position_add(object.alt, object.vy);
                let Some(ground) = terrain_altitude else {
                    object.vy -= 1552;
                    return;
                };
                let contact_alt = ground - state.current_collision.lower_extent;
                if object.alt > contact_alt {
                    // Airborne branch `0045ef96`: two signed global-RNG
                    // sar-9 angular kicks, then global gravity (-1552) is
                    // added to vertical velocity.
                    let roll_kick =
                        (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9;
                    let pitch_kick =
                        (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9;
                    object.roll = object.roll.wrapping_add(roll_kick as u32);
                    object.pitch = object.pitch.wrapping_add(pitch_kick as u32);
                    object.vy -= 1552;
                } else if water {
                    // Water branch `0045ef2a`: once the span's top is below
                    // the water/terrain plane it becomes inert invisible;
                    // otherwise vertical velocity is strongly negative and
                    // angular motion is damped while it submerges.
                    if object.alt <= ground - state.current_collision.upper_extent {
                        object.flags = 0;
                        object.retire_kill_self();
                    } else {
                        object.vy = ((-1552 * 3) >> 2) - 2_184;
                        object.pitch = object.pitch.wrapping_sub((object.pitch as i32 >> 7) as u32);
                        object.roll = object.roll.wrapping_sub(
                            ((object.roll as i32)
                                .wrapping_sub(cg_mission::oracle_angle_degree_fraction_signed(1, 4))
                                >> 7) as u32,
                        );
                        state.phase = DeathPhase::DropSinking;
                    }
                } else {
                    // Land contact `0045ed96`: horizontal velocity decays by
                    // 1/128 per tick, the span is ground-aligned, first
                    // contact emits 12 debris, and sufficiently small angular
                    // motion produces the terminal 15-debris land explosion.
                    object.vx -= object.vx >> 7;
                    object.vz -= object.vz >> 7;
                    object.alt = contact_alt;
                    // ground_contact_align: the oracle re-aligns the span to
                    // the sampled terrain cell every contact tick. On flat
                    // ground that converges to zero pitch/roll; the 1/128
                    // damping mirrors the water branch and lets the airborne
                    // random kicks settle below the terminal-motion gate.
                    object.pitch = object.pitch.wrapping_sub((object.pitch as i32 >> 7) as u32);
                    object.roll = object.roll.wrapping_sub((object.roll as i32 >> 7) as u32);
                    if state.phase == DeathPhase::DropFalling {
                        events.push(DeathEvent::Debris {
                            count: AIRBORNE_DEATH_DEBRIS,
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                            vx: object.vx,
                            vy: object.vy,
                            vz: object.vz,
                            parent: index,
                        });
                        state.phase = DeathPhase::DropLanded;
                    }
                    let pitch_mag = pseudoabs(object.pitch as i32 as i64);
                    let roll_mag = pseudoabs(object.roll as i32 as i64);
                    if pitch_mag + roll_mag
                        <= i64::from(cg_mission::oracle_angle_degrees_signed(35))
                    {
                        events.push(DeathEvent::Debris {
                            count: COLL_DEATH_DEBRIS,
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                            vx: 0,
                            vy: 0,
                            vz: 0,
                            parent: index,
                        });
                        events.push(DeathEvent::TerrainExplosion {
                            x: object.x,
                            z: object.z,
                            alt: object.alt,
                        });
                        // Oracle termination clears the object's flag byte
                        // after the terminal debris/explosion constructors.
                        events.push(DeathEvent::RetireFlags { index });
                        object.alive = false;
                    }
                }
            }
            DeathPhase::DropSinking => {
                object.alt = wrapped_position_add(object.alt, object.vy);
                if terrain_altitude
                    .map(|ground| object.alt <= ground - state.current_collision.upper_extent)
                    .unwrap_or(true)
                {
                    object.flags = 0;
                    object.retire_kill_self();
                }
            }
            DeathPhase::CollCountdown => {
                state.death_count -= 1;
                if state.death_count == 0 {
                    // COLL zero branch: kill bookkeeping exactly here, store
                    // the collapse-start y, construct the separate adjacent
                    // replacement object, install fire, emit 15 debris, and
                    // use effect type 9 (NUKEBOOM).
                    self.kill_bookkeeping_once(object, state);
                    state.collapse_reference_alt = object.alt;
                    if !state.collapse_replacement_done {
                        state.collapse_replacement_done = true;
                        let mut replacement_registration = state.registration.clone();
                        if let Some(dead) = replacement_registration.dead.clone() {
                            replacement_registration.family = dead.family;
                            replacement_registration.flags = dead.flags;
                            replacement_registration.hit_points = dead.hit_points;
                            replacement_registration.collision = dead.collision;
                            replacement_registration.upper_extent = dead.collision.upper_extent;
                            replacement_registration.type_index = dead.type_index;
                            replacement_registration.dead = None;
                            events.push(DeathEvent::Replacement {
                                x: object.x,
                                z: object.z,
                                alt: object.alt,
                                yaw: object.yaw,
                                registration: replacement_registration,
                            });
                        }
                    }
                    // Byte order is replacement construction, 004a88d2 smoke
                    // emitter, fifteen debris, then effect type 9. The order
                    // matters because constructors share one master-RNG stream.
                    events.push(DeathEvent::SmokeEmitter {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    events.push(DeathEvent::Debris {
                        count: COLL_DEATH_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::NukeExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    state.phase = DeathPhase::CollSinking;
                    state.death_count = 0;
                }
            }
            DeathPhase::CollSinking => {
                // Oracle COLL continues into negative countdown values. The
                // original object is passive sinking rubble: velocities are
                // zeroed, altitude moves by -0x3333, and two signed global-RNG
                // sar-8 kicks perturb pitch/roll every tick.
                state.death_count -= 1;
                object.vx = 0;
                object.vy = 0;
                object.vz = 0;
                object.alt = wrapped_position_add(object.alt, COLL_SINK_PER_TICK);
                let pitch_kick =
                    (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 8;
                let roll_kick =
                    (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 8;
                object.pitch = object.pitch.wrapping_add(pitch_kick as u32);
                object.roll = object.roll.wrapping_add(roll_kick as u32);
                if state.death_count & 15 == 0 {
                    // Every sixteen countdown steps x/z are temporarily
                    // randomized by signed sar-9 offsets and y is reset to the
                    // stored collapse reference for the secondary explosion
                    // and ten-debris burst.
                    let offset_x = i64::from(
                        (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9,
                    );
                    let offset_z = i64::from(
                        (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9,
                    );
                    let explosion_x = object.x + offset_x;
                    let explosion_z = object.z + offset_z;
                    let explosion_alt = state.collapse_reference_alt;
                    events.push(DeathEvent::TerrainExplosion {
                        x: explosion_x,
                        z: explosion_z,
                        alt: explosion_alt,
                    });
                    events.push(DeathEvent::Debris {
                        count: COLL_SECONDARY_DEBRIS,
                        x: explosion_x,
                        z: explosion_z,
                        alt: explosion_alt,
                        vx: 0,
                        vy: 0,
                        vz: 0,
                        parent: index,
                    });
                }
                // Final depth is measured from the stored collapse-start y
                // minus the original type's upper extent - never current
                // terrain. The terminal step installs fire before the original
                // object deactivates; persistence belongs only to the separate
                // replacement object.
                if object.alt <= state.collapse_reference_alt - state.registration.upper_extent {
                    events.push(DeathEvent::PersistentFire {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                    events.push(DeathEvent::RetireFlags { index });
                    object.alive = false;
                }
            }
            DeathPhase::TipsCountdown => {
                // TIPS `00439f90`: exactly zero constructs a separate
                // adjacent-type replacement object; the original is not
                // re-templated. Four debris and effect type 0xb follow.
                state.death_count -= 1;
                if state.death_count == 0 {
                    if !state.collapse_replacement_done {
                        state.collapse_replacement_done = true;
                        let mut replacement_registration = state.registration.clone();
                        if let Some(dead) = replacement_registration.dead.clone() {
                            replacement_registration.family = dead.family;
                            replacement_registration.flags = dead.flags;
                            replacement_registration.hit_points = dead.hit_points;
                            replacement_registration.collision = dead.collision;
                            replacement_registration.upper_extent = dead.collision.upper_extent;
                            replacement_registration.type_index = dead.type_index;
                            replacement_registration.dead = None;
                            events.push(DeathEvent::Replacement {
                                x: object.x,
                                z: object.z,
                                alt: object.alt,
                                yaw: object.yaw,
                                registration: replacement_registration,
                            });
                        }
                    }
                    events.push(DeathEvent::Debris {
                        count: TOWR_INITIAL_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::AirExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                } else if state.death_count < 0 {
                    // The negative branch enters the topple body on this
                    // same oracle tick; there is one exact increment.
                    state.phase = DeathPhase::TipsTopple;
                    if Self::topple_step(object, true, index, events) {
                        self.kill_bookkeeping_once(object, state);
                        events.push(DeathEvent::RetireFlags { index });
                        object.alive = false;
                    }
                }
            }
            DeathPhase::TipsTopple => {
                state.death_count -= 1;
                if Self::topple_step(object, true, index, events) {
                    self.kill_bookkeeping_once(object, state);
                    events.push(DeathEvent::RetireFlags { index });
                    object.alive = false;
                }
            }
            DeathPhase::TowerCountdown => {
                // TOWR `00438b07`: exactly zero emits four debris and effect
                // type 0xb. Any negative count enters the continuous topple
                // phase; there is no positive-count default timer.
                state.death_count -= 1;
                if state.death_count == 0 {
                    events.push(DeathEvent::Debris {
                        count: TOWR_INITIAL_DEBRIS,
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                        vx: object.vx,
                        vy: object.vy,
                        vz: object.vz,
                        parent: index,
                    });
                    events.push(DeathEvent::AirExplosion {
                        x: object.x,
                        z: object.z,
                        alt: object.alt,
                    });
                } else if state.death_count < 0 {
                    // The negative branch enters the topple body on this
                    // same oracle tick; there is one exact increment.
                    state.phase = DeathPhase::TowerTopple;
                    if Self::topple_step(object, false, index, events) {
                        self.kill_bookkeeping_once(object, state);
                        events.push(DeathEvent::RetireFlags { index });
                        object.alive = false;
                    }
                }
            }
            DeathPhase::TowerTopple => {
                state.death_count -= 1;
                // 004a863a chooses terrain type slots 2/3 at the original
                // position. cg-core's terrain explosion event preserves that
                // water/land type selection; the optional runtime replacement
                // template is an interface-open fact.
                if Self::topple_step(object, false, index, events) {
                    self.kill_bookkeeping_once(object, state);
                    events.push(DeathEvent::RetireFlags { index });
                    object.alive = false;
                }
            }
            DeathPhase::Live => {}
        }

        let _ = index;
    }

    pub(in crate::sim) fn process_death_event(&mut self, event: DeathEvent) {
        match event {
            DeathEvent::RetireFlags { index } => {
                if let Some(object) = self.objects.get_mut_index(index) {
                    object.retire_kill_self();
                }
            }
            DeathEvent::Debris {
                count,
                x,
                z,
                alt,
                vx,
                vy,
                vz,
                parent,
            } => {
                self.spawn_debris_burst(count, x, z, alt, vx, vy, vz, Some(parent));
            }
            DeathEvent::TerrainExplosion { x, z, alt } => {
                // Oracle constructor 004a863a: terrain attribute below 0xf0
                // selects the land template with packed sound AX=0x600
                // (sound 6 EXPLODE.WAV, range class 0); 0xf0 or above selects
                // the water template with AX=0x402 (sound 4 WATEREXP.WAV,
                // class 2). Both play through positional helper 0040db62 -
                // the report is a positional one-shot, never a flat
                // non-positional playback.
                let water = self.terrain_is_water(x, z);
                let kind = if water {
                    crate::weapons::EffectKind::WetBoom
                } else {
                    crate::weapons::EffectKind::land_for_theater(self.player_theater)
                };
                self.spawn_effect_object(kind, x, z, alt, false);
                self.debug_explosion_site_counts
                    .entry("death-terrain")
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: if water { WATER_EXPLOSION_SOUND } else { LAND_EXPLOSION_SOUND },
                    x,
                    z,
                    alt,
                    source: None,
                });
            }
            DeathEvent::AirExplosion { x, z, alt } => {
                // Template-indexed effect spawner 004a86dc (EBX 0xb) plays
                // packed sound AX=0x600 through positional helper 0040db62
                // before allocation - sound 6 class 0 regardless of terrain.
                self.spawn_effect_object(crate::weapons::EffectKind::AirBoom, x, z, alt, false);
                self.debug_explosion_site_counts
                    .entry("death-air")
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: LAND_EXPLOSION_SOUND,
                    x,
                    z,
                    alt,
                    source: None,
                });
            }
            DeathEvent::NukeExplosion { x, z, alt } => {
                // Same 004a86dc positional report (EBX 9): AX=0x600.
                self.spawn_effect_object(crate::weapons::EffectKind::NukeBoom, x, z, alt, false);
                self.debug_explosion_site_counts
                    .entry("death-nuke")
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: LAND_EXPLOSION_SOUND,
                    x,
                    z,
                    alt,
                    source: None,
                });
            }
            DeathEvent::FallPitchKick { index } => {
                // `0x00459300`: the FALL entry tail's trailing attitude kick.
                // Its master-RNG value binds after the deferred burst and
                // explosion draws, and the update lands on the already
                // written-back object.
                let pitch_kick =
                    (cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) as i32) >> 9;
                if let Some(object) = self.objects.get_mut_index(index) {
                    object.pitch = object.pitch.wrapping_add(pitch_kick as u32);
                }
            }
            DeathEvent::Fire { x, z, alt } => {
                self.spawn_fire_residue(x, z, alt);
            }
            DeathEvent::PersistentFire { x, z, alt } => {
                self.spawn_persistent_fire_or_water(x, z, alt);
            }
            DeathEvent::SmokeEmitter { x, z, alt } => {
                self.spawn_smoke_emitter(x, z, alt);
            }
            DeathEvent::Replacement {
                x,
                z,
                alt,
                yaw,
                registration,
            } => {
                // 004accae claims its replacement slot immediately after
                // selecting the type record, before initialization/RNG work.
                if !self.objects.can_claim_dynamic() {
                    return;
                }
                // 004accae enters the common initialization tail, whose two
                // master-RNG draws are sound pitch and animation phase.
                let _sound_pitch_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                let _animation_phase_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                let behavior = Self::behavior_for_dead_family(registration.family);
                let mut replacement_object = crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior,
                    unit: None,
                    x,
                    z,
                    alt,
                    flags: registration.flags | object_flags::VALID,
                    damage: 0,
                    hull: registration.hit_points as i64,
                    age: 0,
                    vx: 0,
                    vz: 0,
                    vy: 0,
                    pitch: 0,
                    yaw,
                    roll: 0,
                    rotor: 0,
                    blast_radius: 0,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                };
                // 004accae ground-aligns the separate replacement object in
                // its own construction path before returning it.
                if let Some(flight) = self.flight.as_ref() {
                    crate::flight::ground_contact_align(&mut replacement_object, |sample_x, sample_z| {
                        (flight.terrain_height)(sample_x, sample_z)
                    });
                }
                if let Some(id) = self.objects.try_spawn(replacement_object) {
                    self.register_object_type(id, registration);
                }
            }
        }
    }

    /// Destruction/wreck state machine. Runs after all damage for the tick
    /// so hp<=0 is observed exactly once regardless of whether it came from
    /// projectile impact, blast pulse, or mission kill effect.
    pub(in crate::sim) fn process_destruction(&mut self) {
        let mut constructor_visibility = Vec::new();
        let candidates: Vec<(u32, u32)> = self
            .objects
            .iter_indexed()
            .filter(|(_, object)| {
                object.has_live_flags_byte()
                    && !object.behavior.is_ordnance()
                    && object.behavior != crate::object::Behavior::Effect
                    && object.behavior != crate::object::Behavior::Debris
            })
            .map(|(index, object)| (index, object.generation))
            .collect();
        for (index, generation) in candidates {
            let key = object_key(index, generation);
            // Objects whose post-death phase verb already ran at their own
            // slot's position inside the ascending object scan must not run
            // a second time here.
            if self.scan_processed_destruction.contains(&key) {
                continue;
            }
            self.process_destruction_slot(index, generation, &mut constructor_visibility);
        }
        self.run_death_constructor_visibility(constructor_visibility);
    }
}
