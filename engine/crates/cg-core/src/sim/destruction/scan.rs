use super::*;
use crate::object::object_flags;

impl Sim {
    /// PUFF/CPUF ambient scatter-emitter move verb (`0043915c`/`00439229`).
    /// This runs inside the object's own ascending-scan turn: the emission
    /// calls `spawn_scatter_object` `004a8993`, whose inline master-RNG draw
    /// at `004a89db` lands in the child roll lane - consuming it at the
    /// parent's slot position preserves shared-stream order.
    ///
    /// Oracle order per call: on the global four-phase advance the frame
    /// cell `00492d80` modulo `type+0xaf`; increment the emission counter
    /// `00486d80` every call; jump to the shared death body when hitpoints
    /// are spent (left to the post-scan destruction pass); while alive and
    /// `counter & type+0xb0 == 0`, publish the attitude globals plus the
    /// part-0 attachment transform (`00425744`) into the spawn globals and
    /// construct the scatter child (type index 4, scale lane `0x155550`,
    /// behavior `004a8a4f`, both counter cells zeroed).
    pub(in crate::sim) fn tick_puff_emitter_verb(
        object: &mut crate::object::Object,
        index: u32,
        tick: i64,
        wind_rng: &mut u32,
        destruction: &mut std::collections::HashMap<u64, DestructionState>,
        scan_processed: &mut std::collections::HashSet<u64>,
        smoke_spawns: &mut Vec<(u32, crate::object::Object)>,
    ) {
        let key = object_key(index, object.generation);
        if scan_processed.contains(&key) {
            return;
        }
        let Some(state) = destruction.get_mut(&key) else {
            return;
        };
        if !matches!(
            state.structure_verb,
            StructureMoveVerb::Puff | StructureMoveVerb::Cpuf
        ) {
            return;
        }
        let object_tick = tick + 1;
        if object_tick & 3 == 0 {
            let low = (state.frame as u8).wrapping_add(1);
            state.frame = (state.frame & !(u8::MAX as u32)) | u32::from(low);
            if low >= state.move_frames {
                state.frame &= !(u8::MAX as u32);
            }
        }
        state.emission_counter = state.emission_counter.wrapping_add(1);
        if object.hull <= 0 {
            // The verb jumps to the shared structure death body, which the
            // post-scan destruction pass already runs for this object.
            return;
        }
        // Alive emitters already ran their whole verb here; the post-scan
        // pass must not tick the state a second time.
        scan_processed.insert(key);
        if state.emission_counter & u32::from(state.move_rate) != 0 {
            return;
        }
        let attachment = state
            .registration
            .body_attachments
            .first()
            .copied()
            .unwrap_or([0, 0, 0]);
        let stack = [cg_mission::TransformEntry {
            pitch: object.pitch,
            roll: object.roll,
            yaw: object.yaw,
        }];
        let (delta_x, delta_z, altitude_delta) = cg_mission::attachment_displacement(
            attachment,
            PLAYER_OBJECT_SCALE,
            &stack,
            stack.len(),
        );
        let spawn_x = crate::object::object_position_add(object.x, i64::from(delta_x));
        let spawn_z = crate::object::object_position_add(object.z, i64::from(delta_z));
        let spawn_alt = crate::object::object_position_add(object.alt, i64::from(altitude_delta));
        // Inline LCG at `004a89db` - the child's roll lane. The remaining
        // spawn_scatter_object stores are immediate constants: active=1,
        // scale `0x15555 << 4`, behavior `004a8a4f`, type index 4, and the
        // `00484d80`/`00492d80` counter cells zeroed.
        let roll_bits = cg_mission::ai::advance_oracle_rng_at(wind_rng, 0x004a_89db);
        let speed = 5461i32;
        let drift_x = -crate::flight::fmul31(speed, crate::flight::oracle_sin(roll_bits));
        let drift_z = -crate::flight::fmul31(speed, crate::flight::oracle_cos(roll_bits));
        smoke_spawns.push((index, crate::object::Object {
            generation: 0,
            alive: true,
            behavior: crate::object::Behavior::Effect,
            unit: None,
            x: spawn_x,
            z: spawn_z,
            alt: spawn_alt,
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
        }));
    }

    /// Whether the slot holds a live LOCO/BOXC train car whose own move
    /// verb (`00438eed`) must run at its position inside the ascending
    /// object scan - the same fold PUFF/CPUF use so the consist's
    /// master-RNG draws land between the surrounding slots' draws.
    pub(in crate::sim) fn is_loco_scan_verb(&self, index: u32, generation: u32) -> bool {
        self.destruction
            .get(&object_key(index, generation))
            .is_some_and(|state| {
                state.phase == DeathPhase::Live
                    && state.structure_verb == StructureMoveVerb::Loco
            })
    }

    /// Consist-link resolution from the oracle "Number of Train Cars"
    /// helper (`00438e99`): over the car table each car's parent is the
    /// z-nearest car strictly ahead (`0x48ad80`); the frontmost car keeps
    /// -1 and runs the head path. The oracle builds the table at
    /// construction while cars still sit on their POS placements, so the
    /// lazy first-call resolution sees the same ordering.
    fn resolve_loco_parent(&self, index: u32) -> i64 {
        let Some(car) = self.objects.get_index(index) else {
            return -1;
        };
        let mut nearest_ahead: Option<(i32, u32)> = None;
        for (other_index, other) in self.objects.iter_indexed() {
            if other_index == index {
                continue;
            }
            let is_car = self
                .destruction
                .get(&object_key(other_index, other.generation))
                .is_some_and(|state| state.structure_verb == StructureMoveVerb::Loco);
            if !is_car {
                continue;
            }
            // 00438ebb: lane arithmetic is 32-bit - the wrapped difference
            // is tested signed-positive exactly like the oracle.
            let delta_z = (other.z as i32).wrapping_sub(car.z as i32);
            if delta_z > 0 && nearest_ahead.is_none_or(|(distance, _)| delta_z < distance) {
                nearest_ahead = Some((delta_z, other_index));
            }
        }
        nearest_ahead
            .map(|(_, car_index)| i64::from(car_index))
            .unwrap_or(-1)
    }

    /// Live body of oracle verb 00438eed (`loco`/`boxc`). Each car copies
    /// the stored speed lane of the nearest consist car ahead
    /// (`0x48ad80`/`0x498d80`); the head instead integrates the brake
    /// (control byte `0x46c580 & 0x10`, seeded by POS byte 3 and rewritten
    /// by SETA) or accelerates toward `type+0xb0 << 10` in `>>8` steps.
    /// z advances by the stored speed. On each object-phased 16-tick
    /// cadence a speed of `0x38e3` or more consumes the `00439077`
    /// master-RNG draw, `draw >> 6` feeding the rock target lane
    /// (`0x476d80`); a slower consist zeroes it instead.
    pub(in crate::sim) fn tick_loco_car_slot(&mut self, index: u32, generation: u32) {
        let key = object_key(index, generation);
        let phase = self.ground_phase_tick(index);
        let unresolved = self
            .destruction
            .get(&key)
            .is_some_and(|state| state.loco_parent == i64::MIN);
        if unresolved {
            let parent = self.resolve_loco_parent(index);
            if let Some(state) = self.destruction.get_mut(&key) {
                state.loco_parent = parent;
            }
        }
        let (parent_slot, rate_scale, mut speed) = {
            let Some(state) = self.destruction.get(&key) else {
                return;
            };
            if state.structure_verb != StructureMoveVerb::Loco
                || state.phase != DeathPhase::Live
            {
                return;
            }
            (
                state.loco_parent,
                i64::from(state.move_rate) << 10,
                state.loco_speed,
            )
        };
        let id = crate::object::ObjectId { index, generation };
        let Some(car) = self.objects.get_index(index).cloned() else {
            return;
        };
        if car.generation != generation || !car.has_live_flags_byte() {
            return;
        }
        let (route, control) = self.objects.route_control(id).unwrap_or((0, 0));
        // 00438f4d..00438fcf: before the speed ramp, a consist head with a
        // nonzero route byte tests its current compiled waypoint in the
        // x/z plane. Capture writes the `(unit<<8)+route` WAYP latch, then
        // consumes DAT_004606b0: explicit link bytes win, while 0xff is the
        // sequential-next sentinel. This is the only route-capture path a
        // train consist has; the player-only periodic WAYP scan never runs
        // for NPC movers.
        if parent_slot < 0 && route != 0 {
            if let Some((waypoint_x, waypoint_z)) = self.compiled_waypoint_position(route) {
                let delta_x = wrapped_position_delta(waypoint_x - car.x);
                let delta_z = wrapped_position_delta(waypoint_z - car.z);
                if octagonal_hdist(delta_x, delta_z) <= LOCO_ROUTE_CAPTURE_RANGE {
                    if let Some(unit) = car.unit {
                        self.set_waypoint_latch(unit, UnitRef(u32::from(route)));
                    }
                    let link = self.compiled_route_link(route);
                    let next_route = if link == u8::MAX { route.wrapping_add(1) } else { link };
                    self.objects.write_route_control(id, next_route, control);
                }
            }
        }
        if parent_slot >= 0 {
            // 00438efa..00438f01: before reading the speed lane the child
            // tests the PARENT's hitpoint lane. A nonpositive parent lane
            // jumps straight to the consist dead tail - killing a consist
            // car cascades down every car behind it, which is how
            // destroying the lead locomotive stops the train.
            let parent_generation = self
                .objects
                .get_index(parent_slot as u32)
                .map(|parent| parent.generation)
                .unwrap_or(0);
            let parent_hull = self
                .objects
                .get_index(parent_slot as u32)
                .map(|parent| parent.hull)
                .unwrap_or(0);
            if parent_hull <= 0 {
                self.loco_dead_tail(index, generation);
                return;
            }
            // 00438f07: the child reads the parent's CURRENT stored lane -
            // if the parent's verb already ran at its own scan slot this
            // tick the value is fresh, otherwise it is one tick stale.
            speed = self
                .destruction
                .get(&object_key(parent_slot as u32, parent_generation))
                .map(|state| state.loco_speed)
                .unwrap_or(0);
        } else if control & 16 != 0 {
            // Brake set: decay toward zero by rate_scale>>8 (00438ff7).
            speed = if speed <= 0 { 0 } else { speed - (rate_scale >> 8) };
        } else {
            // Released: accelerate toward rate_scale by rate_scale>>8
            // (00439014).
            speed = if speed >= rate_scale {
                rate_scale
            } else {
                speed + (rate_scale >> 8)
            };
        }
        // 00439027/0043902e: store the lane and advance z by it.
        if let Some(state) = self.destruction.get_mut(&key) {
            state.loco_speed = speed;
        }
        if let Some(car_slot) = self.objects.get_mut_index(index) {
            car_slot.z = wrapped_position_add(car_slot.z, speed);
        }
        // 0043905d/0043906f: object-phased 16-tick cadence; speed at or
        // above 0x38e3 consumes the 00439077 draw into the rock lane.
        if phase & 15 == 0 {
            if speed >= 14563 {
                let draw = cg_mission::advance_oracle_rng_at(&mut self.wind.rng, 0x0043_907c);
                if let Some(state) = self.destruction.get_mut(&key) {
                    state.loco_rock_target = i64::from(draw as i32) >> 6;
                }
            } else if let Some(state) = self.destruction.get_mut(&key) {
                state.loco_rock_target = 0;
            }
        }
        // 00439124..0043912f: the own-hitpoint test sits at the END of the
        // oracle verb, after integration - a car whose lane went
        // nonpositive this tick still completes one final speed
        // integration before falling into the dead tail.
        if car.hull <= 0 {
            self.loco_dead_tail(index, generation);
        }
    }

    /// Consist dead tail `00439130`: master-RNG draw at the verb's own scan
    /// position, `draw >> 4` added into the yaw lane (`0x47ed80`) as the
    /// derail spin, and the activity byte cleared. The oracle then installs
    /// the friction-coast verb `0043893d` and enters the countdown
    /// destruction body `00438a60`; this port routes the car into the
    /// post-scan destruction pass by forcing the hitpoint lane nonpositive,
    /// which retemplates it into the wreck chain - the coast slide of
    /// `0043893d` is not yet ported, so cars stop at the retemplate rather
    /// than sliding out their remaining speed.
    fn loco_dead_tail(&mut self, index: u32, generation: u32) {
        let key = object_key(index, generation);
        let already_dead = self
            .objects
            .get_index(index)
            .map(|object| object.hull <= 0)
            .unwrap_or(true);
        let draw = cg_mission::advance_oracle_rng_at(&mut self.wind.rng, 0x0043_9135);
        if let Some(object) = self.objects.get_mut_index(index) {
            object.yaw = object.yaw.wrapping_add((draw as i32 >> 4) as u32);
            if !already_dead {
                object.hull = 0;
            }
        }
        if let Some(state) = self.destruction.get_mut(&key) {
            state.activity_byte = 0;
            // The oracle tail installs the wreck verb 0043893d into the
            // object verb lane - the consist verb 00438eed NEVER runs again
            // for a dead car. That permanence matters here because the
            // ground-death retemplate restores positive hitpoints and the
            // Live phase: without the verb replacement the consist verb
            // would resume copying parent speed and the destroyed train
            // would start moving again. The friction-coast slide of
            // 0043893d is not yet ported, so the verb lane simply leaves
            // the consist family.
            state.structure_verb = StructureMoveVerb::None;
        }
    }

    /// Whether the object key's destruction state holds a post-death phase
    /// verb that must run at the object's own position inside the ascending
    /// object scan (the FALL wreck family et al.).
    pub(in crate::sim) fn destruction_has_scan_verb(&self, key: u64) -> bool {
        self.destruction
            .get(&key)
            .is_some_and(|state| state.phase != DeathPhase::Live)
    }

    /// caseD `hp<=0` head (004aaaef dump lines 303..349). Runs at the
    /// player's own scan position each dead tick while the slot still
    /// carries the caseD verb: once-only `0x3a778` kill bookkeeping
    /// (0043a7c8 classify + `0xaa820` latch), the `0x466d80` activity byte
    /// clear, and the `0xaa348 = 0xfff40003` altitude floor. Returns true
    /// while the shared servo/integration tail should still run this tick.
    /// On terrain contact (`0x4a2d80`) the oracle branch instead emits the
    /// twelve-chunk burst and `004a863a`, retemplates to the FALL wreck
    /// record (type index 0x10 - `0042f204`), and returns before the tail;
    /// the next tick's FALL verb then runs at this scan position through
    /// the `FallingWreck` phase.
    pub(in crate::sim) fn case_d_death_head(&mut self, index: u32, generation: u32) -> bool {
        let key = object_key(index, generation);
        let Some(mut object) = self.objects.get_index(index).cloned() else {
            return false;
        };
        let mut state = self
            .destruction
            .get(&key)
            .cloned()
            .unwrap_or_else(|| {
                DestructionState::new(
                    ObjectTypeRegistration::unregistered(Self::behavior_family(object.behavior)),
                    object.flags,
                    index,
                )
            });
        if let Some(source) = self.fatal_damage_sources.get(&key).copied() {
            state.damage_source = source;
        }
        state.scoring_flags = object.flags;
        self.kill_bookkeeping_once(&mut object, &mut state);
        state.activity_byte = 0;
        // DAT_004aa7c6 is a second per-object byte the oracle clears here;
        // no cg-core lane binds it yet.
        object.dynamics.gear_offset = -((12 << 16) - 3);
        let mut events = Vec::new();
        let continue_tail = if object.dynamics.ground_contact_prev {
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
                alt: object.alt,
            });
            // `DAT_0040eb48 < 2` single-player morph: FALL verb lane, flags
            // byte = `DAT_0042f2b1`, hp = `DAT_0042f2a4`, type record
            // `0042f204` (index 0x10). Multiplayer would take the
            // `00437eac` respawn initializer instead; single-player replay
            // convergence covers only the `DAT_0040eb48 < 2` branch.
            // The wreck record comes from the bound dead registration -
            // 0x10 deadcoma for the Comanche hull the oracle knows, 0x0e
            // deadcopt for every other airframe (the same generic wreck
            // NPC helicopters morph onto) - with the oracle's 0x10 as the
            // fallback when no registration bound.
            Self::retemplate_dead_visual(&mut object, &mut state);
            state.current_type_index = state
                .registration
                .dead
                .as_ref()
                .map_or(16, |dead| dead.type_index);
            state.current_family = MoveFamily::Fall;
            object.behavior = crate::object::Behavior::FixedWing;
            object.flags = (object.flags & !object_flags::FLAGS_BYTE) | object_flags::VALID;
            object.hull = 0;
            state.activity_byte = 0;
            state.phase = DeathPhase::FallingWreck;
            false
        } else {
            object.dynamics.rotor_rail = 0;
            object.dynamics.rotor_out = 0;
            object.dynamics.collective_eff = 0;
            if let Some(record) = self.oracle_control_record.as_mut() {
                record.clear_status_bytes();
            }
            state.death_count += 1;
            if state.death_count == 15 {
                let draw = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                if let Some(record) = self.oracle_control_record.as_mut() {
                    record.write_control_dword_le(draw & ((1 << 24) - 1));
                }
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
                events.push(DeathEvent::AirExplosion {
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                });
            }
            true
        };
        // Write the parent back before materializing spawned children so
        // their constructors bind at this scan position against post-head
        // lanes.
        if let Some(slot) = self.objects.get_mut_index(index) {
            *slot = object;
        }
        self.destruction.insert(key, state);
        for event in events {
            self.process_death_event(event);
        }
        continue_tail
    }

    /// One object's destruction-state tick. In the oracle the post-death
    /// move verb runs inside the object's own behavior call at its slot's
    /// position in the single ascending scan, so aircraft-phase callers may
    /// invoke this directly at the object's scan position; the post-scan
    /// `process_destruction` pass handles every object the scan did not
    /// reach (live objects whose death transition is charged to the
    /// attacker's turn, plus non-airframe families).
    pub(in crate::sim) fn process_destruction_slot(
        &mut self,
        index: u32,
        generation: u32,
        constructor_visibility: &mut Vec<(u32, u32)>,
    ) {
        let key = object_key(index, generation);
        let had_registration = self.destruction.contains_key(&key);
        let mut state = self.destruction.remove(&key).unwrap_or_else(|| {
            let (family, object_flags) = self
                .objects
                .get_mut_index(index)
                .map(|object| (Self::behavior_family(object.behavior), object.flags))
                .unwrap_or((MoveFamily::Other, 0));
            DestructionState::new(ObjectTypeRegistration::unregistered(family), object_flags, index)
        });
        if let Some(source) = self.fatal_damage_sources.get(&key).copied() {
            state.damage_source = source;
        }
        let Some(mut working_object) = self.objects.get_mut_index(index).cloned() else {
            return;
        };
        let needs_live_structure_tick = state.structure_verb != StructureMoveVerb::None
            || matches!(
                state.current_family,
                MoveFamily::Fuel
                    | MoveFamily::Funs
                    | MoveFamily::Bust
                    | MoveFamily::Coll
                    | MoveFamily::Towr
            );
        if !working_object.alive
            || (state.phase == DeathPhase::Live
                && working_object.hull > 0
                && !needs_live_structure_tick)
        {
            if had_registration {
                self.destruction.insert(key, state);
            }
            return;
        }
        let mut events = Vec::new();
        // Work on a clone so the destruction helpers can use terrain and
        // bookkeeping services on `self` without aliasing the arena slot.
        // The completed object state is written back before any debris or
        // effect spawns are allocated.
        self.update_destruction_object(index, &mut working_object, &mut state, &mut events);
        let keep_state = working_object.alive || state.kill_bookkept;
        if let Some(slot) = self.objects.get_mut_index(index) {
            *slot = working_object;
        }
        if keep_state || had_registration {
            self.destruction.insert(key, state);
        }
        for event in events {
            let before_stamps = self.constructor_slot_stamps();
            self.process_death_event(event);
            let after_stamps = self.constructor_slot_stamps();
            constructor_visibility.extend(
                Self::newly_constructed_slots(&before_stamps, &after_stamps)
                    .into_iter()
                    .map(|slot| (index, slot)),
            );
        }
    }
}
