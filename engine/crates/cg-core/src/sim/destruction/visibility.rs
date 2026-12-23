use super::*;

impl Sim {
    /// First visibility tick for a death-constructed debris object. Oracle
    /// TOSS stores positions only while airborne; on terrain contact the
    /// type-8 constructor runs before kill-self and therefore copies the
    /// pre-impact source position, then the source slot is retired.
    fn visibility_tick_debris(
        &mut self,
        index: u32,
        pending: &mut std::collections::BTreeMap<u32, ()>,
    ) {
        let Some(mut object) = self.objects.get_index(index).cloned() else {
            return;
        };
        object.age += 1;
        let angular_step = object.rotor as u32;
        object.yaw = object.yaw.wrapping_add(angular_step);
        object.roll = object.roll.wrapping_add(angular_step);
        if object.age & 1 == 0 && object.age > DEBRIS_AGE_CAP {
            object.retire_kill_self();
        }
        if object.has_live_flags_byte() {
            object.vy += DEBRIS_GRAVITY;
            let new_x = wrapped_position_add(object.x, object.vx);
            let new_z = wrapped_position_add(object.z, object.vz);
            let new_alt = wrapped_position_add(object.alt, object.vy);
            let ground = self
                .flight
                .as_ref()
                .map(|services| (services.terrain_height)(new_x as i32, new_z as i32) as i64);
            if ground.map(|ground_height| new_alt <= ground_height).unwrap_or(false) {
                // 004a86b6 enters the common effect tail through positional
                // sound helper 0040db62, whose pitch draw precedes object
                // allocation and is consumed even when the table is full.
                let _sound_pitch_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                let mut impact = crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior: crate::object::Behavior::Effect,
                    unit: None,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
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
                };
                // Same common-tail residue as spawn_effect_object: the
                // claimed slot keeps pitch, yaw, the spin lane, and the
                // velocity lanes of its previous occupant.
                if let Some((pitch, yaw, _roll, rotor, velocity_x, velocity_z, velocity_y, _hull)) =
                    self.previous_dynamic_slot_lanes()
                {
                    impact.pitch = pitch;
                    impact.yaw = yaw;
                    impact.rotor = rotor;
                    impact.vx = velocity_x;
                    impact.vz = velocity_z;
                    impact.vy = velocity_y;
                }
                if let Some(child) = self.try_spawn_effect_object(impact) {
                    if child.index > index {
                        pending.insert(child.index, ());
                    }
                }
                object.retire_kill_self();
            } else {
                object.x = new_x;
                object.z = new_z;
                object.alt = new_alt;
                object.pitch = object.pitch.wrapping_sub(object.vy as u32);
            }
        }
        if let Some(slot) = self.objects.get_mut_index(index) {
            *slot = object;
        }
    }

    /// First visibility tick for the effect objects produced by destruction
    /// constructors. These constructors install age-zero objects; fire and
    /// smoke-controller state advance exactly once when a later table slot is
    /// reached in the same oracle object scan. Death-path explosions are
    /// visual-only (no blast-pulse tick installation), so no area-damage scan
    /// is reproduced here.
    fn visibility_tick_effect(&mut self, index: u32) {
        let Some(mut object) = self.objects.get_index(index).cloned() else {
            return;
        };
        object.age += 1;
        // Role markers newer than the smoke-child/artillery sites live in
        // `effect_role_lane` so `rotor` can carry the oracle's residue spin
        // lane verbatim; constructors that still tag `rotor` dispatch by
        // fallback.
        let role = self
            .effect_role_lane
            .get(&index)
            .copied()
            .unwrap_or(object.rotor);
        match role {
            EFFECT_ROLE_FIRE => {
                if self.ground_phase_tick(index) & 3 == 0 {
                    // 004a9dfe: the countdown at 0049cd80 drops by four per
                    // open tick; expiry zeroes the flags and activity bytes.
                    let life = self.fire_life_lane.get(&index).copied().unwrap_or(0) - 4;
                    if life <= 0 {
                        object.damage = 0;
                        object.retire_kill_self();
                        self.fire_life_lane.remove(&index);
                        self.effect_role_lane.remove(&index);
                    } else {
                        self.fire_life_lane.insert(index, life);
                        object.damage = 10 - (life >> 4).min(6);
                        // Frame counter 00492d80 wraps at the type's +0xaf
                        // frame count (four for FIRE).
                        let frame = self
                            .effect_frame_lane
                            .get(&index)
                            .copied()
                            .unwrap_or(0);
                        self.effect_frame_lane
                            .insert(index, if frame + 1 >= 4 { 0 } else { frame + 1 });
                    }
                }
            }
            EFFECT_ROLE_ARTILLERY_SPAWNER | EFFECT_ROLE_ARTILLERY_ROUND => {
                // Both artillery controller constructors install positive
                // countdowns. Their first visible tick only decrements those
                // countdowns; expiry effects cannot occur on that tick.
                object.vx -= 1;
            }
            EFFECT_ROLE_SMOKE_CHILD => {
                // 004a8a4f: scale +0xaaa, alt +0x5555, and the same
                // `0x1555 + wind_x` drift on both horizontal axes; the
                // 00492d80 frame advances on the phased `^slot & 0xf`
                // cadence.
                object.blast_radius += SMOKE_CHILD_SCALE_STEP;
                object.alt = wrapped_position_add(object.alt, SMOKE_CHILD_RISE_STEP);
                let drift = i64::from(self.wind.vector_x) + 5461;
                object.x = wrapped_position_add(object.x, drift);
                object.z = wrapped_position_add(object.z, drift);
                if self.ground_phase_tick(index) & 15 == 0 {
                    let frame = self
                        .effect_frame_lane
                        .get(&index)
                        .copied()
                        .unwrap_or(0)
                        + 1;
                    if frame >= crate::weapons::EffectKind::Smoke.flipbook_frames() as i32 {
                        object.retire_kill_self();
                    } else {
                        self.effect_frame_lane.insert(index, frame);
                    }
                }
            }
            EFFECT_ROLE_SMOKE_EMITTER => {
                // Age one is before the 32-tick child cadence and the 480-tick
                // retirement boundary; the increment itself is the visible effect.
            }
            _ => {
                if let Some(kind) = crate::weapons::EffectKind::from_object_flags(object.flags) {
                    self.effect_frame_lane
                        .insert(index, kind.frame_at(object.age) as i32);
                    if object.age >= kind.ttl() {
                        object.retire_kill_self();
                    }
                }
            }
        }
        if let Some(slot) = self.objects.get_mut_index(index) {
            *slot = object;
        }
    }

    /// Reproduce the portion of oracle constructor visibility that is local
    /// and high-confidence: a constructor invoked while behavior at slot N is
    /// running inserts into the fixed table immediately, and the ascending
    /// object scan reaches that new object later in the same pass when its
    /// slot is greater than N. Rust's main object loop is borrow-driven and
    /// batches constructors, so the batched constructors are caught up here
    /// in ascending slot order. Constructors inserted at or below N remain
    /// invisible until the next tick, exactly as in the oracle scan. The
    /// `constructed` pairs are `(constructor-caller slot, child slot)` -
    /// used by both the destruction dispatch and the post-loop ordnance
    /// resolution paths, since ordnance/deferred effect spawns are equally
    /// constructed inside an object's turn in the oracle.
    pub(in crate::sim) fn run_death_constructor_visibility(&mut self, constructed: Vec<(u32, u32)>) {
        let mut pending = std::collections::BTreeMap::new();
        for (parent_index, child_index) in constructed {
            if child_index > parent_index {
                pending.insert(child_index, ());
            }
        }
        while let Some(index) = pending.keys().next().copied() {
            pending.remove(&index);
            let behavior = self
                .objects
                .get_index(index)
                .filter(|object| object.has_live_flags_byte())
                .map(|object| object.behavior);
            match behavior {
                Some(crate::object::Behavior::Debris) => {
                    self.visibility_tick_debris(index, &mut pending)
                }
                Some(crate::object::Behavior::Effect) => self.visibility_tick_effect(index),
                _ => {}
            }
        }
    }
}
