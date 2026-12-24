use super::*;
use crate::object::object_flags;

impl Sim {
    pub(in crate::sim) fn behavior_family(behavior: crate::object::Behavior) -> MoveFamily {
        match behavior {
            crate::object::Behavior::Vehicle => MoveFamily::GroundVehicle,
            crate::object::Behavior::Helicopter | crate::object::Behavior::FixedWing => {
                MoveFamily::Aircraft
            }
            crate::object::Behavior::Debris => MoveFamily::Toss,
            _ => MoveFamily::Other,
        }
    }

    pub(in crate::sim) fn kill_bookkeeping_once(
        &mut self,
        object: &mut crate::object::Object,
        state: &mut DestructionState,
    ) {
        if state.kill_bookkept {
            return;
        }
        state.kill_bookkept = true;
        let victim_slot = i64::from(state.object_slot);
        let attacker_slot = state.damage_source;
        let victim_flags = state.scoring_flags;
        let victim_unit = object.unit;
        // Wingman identity is presentation metadata for observer feeds:
        // resolve both lanes against the registered wingman table while the
        // arena still holds the generation the oracle owner lane refers to.
        let victim_id = crate::object::ObjectId {
            index: state.object_slot,
            generation: object.generation,
        };
        let victim_wingman = self.wingman_objects.contains(&victim_id);
        let attacker_wingman = attacker_slot >= 10 && {
            let index = attacker_slot as u32;
            let generation = self.objects.slot_generation(index);
            generation != 0
                && self
                    .wingman_objects
                    .contains(&crate::object::ObjectId { index, generation })
        };
        self.kill_events.push(KillEvent {
            victim_slot: state.object_slot,
            attacker_slot,
            victim_type_index: state.current_type_index,
            victim_flags,
            attacker_wingman,
            victim_wingman,
        });
        if let Some(unit) = victim_unit {
            *self.kill_counts.entry(unit.0).or_insert(0) += 1;
        }

        // Oracle player-death accounting is victim-indexed and independent
        // of attribution: every death of player-table slots 0..9 charges that
        // victim's `DAT_0043a778` lane before the shared kill body.
        let victim_is_player_slot = (0..10).contains(&victim_slot);
        if victim_is_player_slot {
            let victim_stats = &mut self.player_kill_stats[victim_slot as usize];
            victim_stats.deaths = victim_stats.deaths.saturating_add(1);
        }

        // Oracle 0043a7c8 classification. Non-player victims first require
        // bad-team bit 0x40 for either enemy lane; bit 0x20 then selects the
        // high-priority target lane. Without 0x40, good-team bit 0x80 is
        // fratricide and teamless victims are neutral/other units. A player
        // victim killed by another player slot charges `DAT_0043a750`
        // directly; suicide/self damage has no attacker kill lane.
        if (0..10).contains(&attacker_slot) {
            let attacker_index = attacker_slot as usize;
            let stats = &mut self.player_kill_stats[attacker_index];
            if victim_is_player_slot {
                if victim_slot != attacker_slot {
                    stats.player_kills = stats.player_kills.saturating_add(1);
                }
            } else if victim_flags & object_flags::BAD_TEAM_GOOD_TARGET != 0 {
                if victim_flags & object_flags::HIGH_PRIORITY_TARGET != 0 {
                    stats.targets = stats.targets.saturating_add(1);
                } else {
                    stats.others = stats.others.saturating_add(1);
                }
            } else if victim_flags & object_flags::GOOD_TEAM_BAD_TARGET != 0 {
                stats.fratricide = stats.fratricide.saturating_add(1);
            } else {
                stats.neutral = stats.neutral.saturating_add(1);
            }
        }

        // Oracle 0043a7ed..0043a858: a victim with a nonzero objective lane
        // decrements that lane and the global remaining-objective count. The
        // same victim charges the per-player co-op target lane only when the
        // kill was caused by player slots 0..9.
        if let Some(unit) = victim_unit {
            if unit.0 < 64 && self.objective_lanes[unit.0 as usize] != 0 {
                self.objective_lanes[unit.0 as usize] -= 1;
                self.objective_remaining -= 1;
                if (0..10).contains(&attacker_slot) {
                    let stats = &mut self.player_kill_stats[attacker_slot as usize];
                    stats.mission_objectives = stats.mission_objectives.saturating_add(1);
                }
            }
        }

        self.fatal_damage_sources
            .remove(&object_key(state.object_slot, object.generation));
        // Oracle death bookkeeping rewrites the object's mission-unit byte to
        // 0x1f after charging the kill to its old unit. That detached-unit
        // write is part of radar visibility: wreck templates ordinarily keep
        // only their collision bit, so they no longer inherit the original
        // unit's nonzero objective lane.
        object.unit = Some(UnitRef(31));
    }

    pub(in crate::sim) fn behavior_for_dead_family(family: MoveFamily) -> crate::object::Behavior {
        match family {
            MoveFamily::Fall => crate::object::Behavior::FixedWing,
            MoveFamily::Toss => crate::object::Behavior::Debris,
            _ => crate::object::Behavior::Structure,
        }
    }

    /// The common weapon/blast damage body forces the victim's countdown
    /// cell to one even when the victim survives. Registrations exist for
    /// mission objects; unregistered fallback objects cannot carry the byte
    /// across their later lazy registration, by design of that fallback.
    pub(in crate::sim) fn force_damage_countdown(&mut self, index: u32) {
        let generation = self.objects.get_index(index).map(|object| object.generation);
        if let Some(generation) = generation {
            if let Some(state) = self.destruction.get_mut(&object_key(index, generation)) {
                state.death_count = 1;
            }
        }
    }

    /// Apply one ELIM/VAPO group action with the oracle's parallel-array
    /// semantics: scan ascending fixed object slots, and for each member whose
    /// hull is still positive zero that hull and write the scheduled shared
    /// damage/death countdown. ELIM consumes one master-RNG draw per positive
    /// member (`(random & 0xff) + 1`); VAPO consumes none and writes 1. The
    /// countdown write is what allows FUNS/TIPS/BUST-family objects to reach
    /// their exact zero-count destruction events rather than parking inertly
    /// with a zero hull.
    pub(in crate::sim) fn apply_group_destruction_effect(&mut self, effect: &Effect, unit: UnitRef) {
        let members: Vec<(u32, bool)> = self
            .objects
            .iter_indexed()
            .filter(|(_, object)| object.unit == Some(unit))
            .map(|(index, object)| (index, object.hull > 0))
            .collect();
        let plan = effect.group_destruction_plan(members, &mut self.wind.rng);
        for scheduled in plan {
            let index = scheduled.object_slot;
            let Some((generation, behavior, flags)) = self
                .objects
                .get_index(index)
                .map(|object| (object.generation, object.behavior, object.flags))
            else {
                continue;
            };
            if let Some(object) = self.objects.get_mut_index(index) {
                object.hull = 0;
            }
            let key = object_key(index, generation);
            if !self.destruction.contains_key(&key) {
                self.destruction.insert(
                    key,
                    DestructionState::new(
                        ObjectTypeRegistration::unregistered(Self::behavior_family(behavior)),
                        flags,
                        index,
                    ),
                );
            }
            if let Some(state) = self.destruction.get_mut(&key) {
                state.death_count = i64::from(scheduled.countdown);
            }
        }
    }

    /// Ambient move-verb prologue shared by the collapse family. The frame
    /// cell is byte-wise: only the low byte increments and compares against
    /// type+0xaf; upper dword bits are preserved.
    pub(in crate::sim) fn tick_structure_prologue(
        object: &mut crate::object::Object,
        state: &mut DestructionState,
        object_tick: i64,
    ) {
        match state.structure_verb {
            StructureMoveVerb::Fuel | StructureMoveVerb::Funs => {
                object.vx >>= 1;
                object.vz >>= 1;
                object.vy >>= 1;
            }
            StructureMoveVerb::Tips | StructureMoveVerb::Coll | StructureMoveVerb::Null => {
                object.vx = 0;
                object.vz = 0;
                object.vy = 0;
            }
            // BUST and TOWR run the animation prologue without a velocity
            // clear/halve step of their own. The PUFF/CPUF emitter verbs
            // and the LOCO/BOXC consist verb perform no velocity work of
            // their own either - the train cars' speed lives in the
            // shared loco_speed lane.
            StructureMoveVerb::Bust
            | StructureMoveVerb::Towr
            | StructureMoveVerb::Puff
            | StructureMoveVerb::Cpuf
            | StructureMoveVerb::Loco
            | StructureMoveVerb::None => {}
        }
        if !state.structure_verb.animated() {
            return;
        }
        state.animation_accum = state
            .animation_accum
            .wrapping_add(u32::from(state.move_rate) << 19);
        if object_tick & 3 == 0 {
            let low = (state.frame as u8).wrapping_add(1);
            state.frame = (state.frame & !(u8::MAX as u32)) | u32::from(low);
            if low >= state.move_frames {
                state.frame &= !(u8::MAX as u32);
            }
        }
    }

    /// Restore hitpoints/behavior from the object's current type pointer,
    /// which may still be the live template when a zero-count event was
    /// skipped or may already have advanced to the adjacent dead template.
    pub(in crate::sim) fn activate_current_template(object: &mut crate::object::Object, state: &mut DestructionState) {
        if state.current_type_index == state.registration.type_index {
            object.hull = state.registration.hit_points;
            object.damage = 0;
            object.behavior = Self::behavior_for_dead_family(state.registration.family);
            return;
        }
        if let Some(dead) = state.registration.dead.clone() {
            object.hull = dead.hit_points;
            object.damage = 0;
            object.behavior = Self::behavior_for_dead_family(dead.family);
        }
    }

    /// TIPS/TOWR negative-count topple step. Returns true exactly when the
    /// pitch cap terminal removal body runs. TIPS emits effect type 0xb at
    /// the cap; TOWR instead invokes the terrain-dependent type-2/3 spawn.
    pub(in crate::sim) fn topple_step(
        object: &mut crate::object::Object,
        tips: bool,
        index: u32,
        events: &mut Vec<DeathEvent>,
    ) -> bool {
        // Oracle negative-count branches (TIPS 00439f90 / TOWR 00438b07)
        // test the unsigned pitch cap BEFORE adding the per-tick tilt:
        // `cmp pitch,0x3c71c6e0; jae terminal` else `pitch += 0xb60b60`.
        // Testing after the add would fire the terminal burst one tick early.
        if object.pitch >= TOWR_TILT_CAP {
            events.push(DeathEvent::Debris {
                count: TOWR_FINAL_DEBRIS,
                x: object.x,
                z: object.z,
                alt: object.alt,
                vx: 0,
                vy: 0,
                vz: 0,
                parent: index,
            });
            if tips {
                events.push(DeathEvent::AirExplosion {
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                });
            } else {
                events.push(DeathEvent::TerrainExplosion {
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                });
            }
            return true;
        }
        object.pitch = object.pitch.wrapping_add(TOWR_TILT_PER_TICK);
        false
    }

    /// Apply the visual half of the oracle's adjacent-type replacement:
    /// the object keeps its slot, but the current type index/template family
    /// advances and render bindings select the dead assembly.
    pub(in crate::sim) fn retemplate_dead_visual(object: &mut crate::object::Object, state: &mut DestructionState) {
        if let Some(dead) = state.registration.dead.clone() {
            state.current_type_index = dead.type_index;
            state.current_family = dead.family;
            state.current_collision = dead.collision;
            // Type+0xad always carries the oracle object-valid baseline bit;
            // the mission crate exposes only the seven positional template
            // flags, so reassemble the complete instance byte here.
            object.flags = dead.flags | object_flags::VALID | OBJECT_DEAD_FLAG;
            object.behavior = Self::behavior_for_dead_family(dead.family);
        } else {
            object.flags |= OBJECT_DEAD_FLAG;
        }
    }

    /// Activate the dead template's flags/hitpoints/behavior vector. Ground
    /// vehicles delay this for 30 ticks; generic ground replacements use the
    /// same template facts immediately at their 15-tick death quantum.
    pub(in crate::sim) fn activate_dead_template(
        object: &mut crate::object::Object,
        state: &mut DestructionState,
    ) -> bool {
        Self::retemplate_dead_visual(object, state);
        let Some(dead) = state.registration.dead.clone() else {
            return false;
        };
        object.hull = dead.hit_points as i64;
        object.damage = 0;
        true
    }
}
