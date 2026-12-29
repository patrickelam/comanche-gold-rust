use super::*;
use crate::object::object_flags;

impl Sim {
    pub(in crate::sim) fn spawn_debris_burst(
        &mut self,
        count: usize,
        x: i64,
        z: i64,
        alt: i64,
        parent_vx: i64,
        parent_vy: i64,
        parent_vz: i64,
        parent: Option<u32>,
    ) {
        for _ in 0..count {
            // Oracle debris construction claims its slot before the first
            // random draw. On table saturation the constructor unwinds before
            // consuming RNG; the death path then continues its counted loop.
            if !self.objects.can_claim_dynamic() {
                continue;
            }
            // 004386d1 consumes exactly six master-RNG values per CHUNK in
            // this order: angular spin, roll, yaw, masked pitch, scale, and
            // frame bit. The vector helpers themselves contain no RNG.
            let spin_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            let roll_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            let yaw_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            let pitch_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng) & !(1 << 30);
            let scale_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            let frame_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            // CHUNK constructor scale fact from destruction-spec §4:
            // scale_extent((rng >>> 0xe) + 0x10000), where scale_extent is
            // low32((value × 0x15555) >> 16). The independent object keeps
            // this visual-only lane packed above the frame bit in `damage`;
            // bit 0 remains the oracle frame/variant selector.
            let debris_visual_scale =
                ((((scale_bits >> 14) + (1 << 16)) as i64) * 87_381) >> 16;

            // 004386d1 forms the ballistic magnitude from the roll draw
            // itself: `(roll & 0x1ffff) + 0xc000`, then feeds the rotation
            // helper at `0x4258d5` the vector `(ebx=0, ecx=-magnitude,
            // ebp=0)` against the basis `0x425a60` builds from lerp-interp
            // lookups of `(0, yaw, pitch)` (`0x45316a`, primary=sin into
            // edi, secondary=cos from the quarter-offset table into esi).
            // The helper applies two plane rotations with its doubling
            // `hi32(2a*b)` multiply: pitch rotates `(ecx, ebp)`, yaw
            // rotates `(ebx, ecx)`:
            //   ecx_pre = hi32(2*(-mag)*cos_p)
            //   ebp(vy) = -hi32(2*(-mag)*sin_p)
            //   ebx(vx) = hi32(2*ecx_pre*sin_y)
            //   ecx(vz) = hi32(2*ecx_pre*cos_y)
            // The fifth draw controls visual scale only; it is not part of
            // the speed.
            let magnitude = 49_152 + ((roll_bits & ((1 << 17) - 1)) as i32);
            let yaw = yaw_bits;
            let pitch = pitch_bits;
            let neg_magnitude = magnitude.wrapping_neg();
            let pitch_component = crate::flight::fmul31_2x(
                neg_magnitude,
                crate::trig_table::oracle_cos_interpolated(pitch),
            );
            let debris_vx =
                crate::flight::fmul31_2x(pitch_component, crate::trig_table::oracle_sin_interpolated(yaw));
            let debris_vz =
                crate::flight::fmul31_2x(pitch_component, crate::trig_table::oracle_cos_interpolated(yaw));
            let debris_vy = crate::flight::fmul31_2x(
                neg_magnitude,
                crate::trig_table::oracle_sin_interpolated(pitch),
            )
            .wrapping_neg();
            if let Some(id) = self.objects.try_spawn(crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Debris,
                unit: None,
                x,
                z,
                alt,
                // CHUNK.AI flags: loader base bit 0x01 plus projectile bit
                // 0x04 (`0100000`). The nonzero oracle byte also marks the
                // slot occupied for the object allocator.
                flags: object_flags::VALID | object_flags::ORDNANCE,
                // Frame/variant low bit plus the visual-scale lane packed
                // from bit 1 upward. Debris does not otherwise use the
                // public damage cell in its TOSS movement body.
                damage: i64::from(frame_bits & 1) | (debris_visual_scale << 1),
                hull: DEBRIS_HP,
                age: 0,
                vx: parent_vx + i64::from(debris_vx),
                vz: parent_vz + i64::from(debris_vz),
                vy: parent_vy + i64::from(debris_vy),
                pitch,
                yaw,
                roll: roll_bits,
                // DAT_00488d80 angular-spin lane - `shr eax,3`, a logical
                // shift: a sign-extended sar would fold 0xe0000000 into the
                // TOSS tick's yaw/roll adds. TOSS applies this same lane to
                // both yaw and roll every tick.
                rotor: i64::from(spin_bits >> 3),
                // The oracle overrides collision radius to 0xaaaa8; the
                // separate scale-extent value derived from scale_bits rides
                // in damage bits above the frame selector.
                blast_radius: cg_mission::position_units_for_feet(8),
                dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
            }) {
                // 004386d1 stores the parent object index in the
                // DAT_0048ad80 owner lane so the fragment's later TOSS scan
                // ignores the wreck it burst from. The same parallel owner
                // table used by ordnance carries that link here.
                if let Some(parent_index) = parent {
                    self.ordnance_owners
                        .insert(object_key(id.index, id.generation), parent_index);
                }
                // The sixth draw also lands on DAT_00492d80 as `draw & 1`
                // (00438816-819) - the flipbook frame lane - replacing any
                // residue from the slot's previous occupant.
                self.effect_frame_lane.insert(id.index, (frame_bits & 1) as i32);
            }
        }
    }

    /// Oracle per-behavior cadence cell `DAT_00449b14`: the frame prologue
    /// stores `mission_tick + 1`, then XORs the object-table index into the
    /// cell for the duration of that object's behavior call. Every cadence
    /// test inside ground movement/turret helpers uses this phased value.
    pub(in crate::sim) fn ground_phase_tick(&self, index: u32) -> u32 {
        (self.tick as u32).wrapping_add(1) ^ index
    }

    /// The oracle object-table lanes persist across slot reuse; a
    /// constructor that does not store to an attitude or velocity lane
    /// leaves the previous occupant's residue. The dynamic vacancy scan
    /// is deterministic, so the residue source is the object in the slot
    /// `try_spawn` is about to claim. Returns (pitch, yaw, roll, rotor,
    /// vx, vz, vy) - `rotor` carries the `00488d80` spin lane, which the
    /// effect constructors also leave unwritten.
    /// Attitude/spin/velocity/hp residue of the slot the next dynamic claim
    /// will overwrite - the oracle's "constructor leaves the lane unwritten"
    /// model for lanes no spawn site binds.
    #[allow(clippy::type_complexity)]
    pub(in crate::sim) fn previous_dynamic_slot_lanes(
        &self,
    ) -> Option<(u32, u32, u32, i64, i64, i64, i64, i64)> {
        let vacancy = self.objects.first_dynamic_vacancy()?;
        let previous_occupant = self.objects.get_index(vacancy)?;
        Some((
            previous_occupant.pitch,
            previous_occupant.yaw,
            previous_occupant.roll,
            previous_occupant.rotor,
            previous_occupant.vx,
            previous_occupant.vz,
            previous_occupant.vy,
            previous_occupant.hull,
        ))
    }

    pub(in crate::sim) fn spawn_effect_object(
        &mut self,
        kind: crate::weapons::EffectKind,
        x: i64,
        z: i64,
        alt: i64,
        damaging: bool,
    ) -> Option<crate::object::ObjectId> {
        // 004a86dc/004a863a enter a common spawn tail whose positional-sound
        // helper unconditionally consumes one master-RNG value for pitch
        // variation before object allocation.
        let _sound_pitch_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
        let mut object = crate::object::Object {
            generation: 0,
            alive: true,
            behavior: crate::object::Behavior::Effect,
            unit: None,
            x,
            z,
            alt,
            // The common oracle effect constructor writes exactly 1 to the
            // flags byte; the high bits remain host kind metadata outside
            // that byte.
            flags: kind.to_object_flags() | 1,
            // Effect construction copies the template hitpoint dword into
            // the object's hp cell. When the blast-pulse tick is explicitly
            // installed, that same cell is the damage payload. `damage` is
            // only the blast-tick installation marker here.
            damage: if damaging { 1 } else { 0 },
            hull: kind.hit_points(),
            age: 0,
            vx: 0,
            vz: 0,
            vy: 0,
            pitch: 0,
            yaw: 0,
            roll: 0,
            rotor: 0,
            blast_radius: if damaging { BLAST_RADIUS } else { 0 },
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        };
        // The common tail leaves pitch, yaw, the 00488d80 spin lane, and
        // the velocity lanes unwritten (residue) but stores zero to roll
        // and the flipbook lanes DAT_00492d80/DAT_0049cd80.
        if let Some((pitch, yaw, _roll, rotor, velocity_x, velocity_z, velocity_y, _hull)) =
            self.previous_dynamic_slot_lanes()
        {
            object.pitch = pitch;
            object.yaw = yaw;
            object.rotor = rotor;
            object.vx = velocity_x;
            object.vz = velocity_z;
            object.vy = velocity_y;
        }
        let id = self.objects.try_spawn(object);
        if let Some(id) = id {
            self.effect_frame_lane.insert(id.index, 0);
            // Generic effects have no custom role - clear a stale FIRE or
            // emitter tag left by the slot's previous occupant so the tick
            // does not misdispatch.
            self.effect_role_lane.remove(&id.index);
            self.fire_life_lane.remove(&id.index);
        }
        id
    }

    /// Owner-linked variant used by ordnance impact constructors. Oracle
    /// effects do not have a dedicated object field for this link; the owner
    /// table is the same parallel owner-link representation used by ordnance.
    pub(in crate::sim) fn spawn_effect_object_with_owner(
        &mut self,
        kind: crate::weapons::EffectKind,
        x: i64,
        z: i64,
        alt: i64,
        damaging: bool,
        owner: i64,
    ) {
        if let Some(id) = self.spawn_effect_object(kind, x, z, alt, damaging) {
            if damaging && owner >= 0 {
                self.ordnance_owners
                    .insert(object_key(id.index, id.generation), owner as u32);
            }
        }
    }

    /// Invisible type-0 smoke emitter `004a88d2`. Its flags intentionally do
    /// not decode to a public visual flipbook; its children are the visible
    /// SMOKE type. Construction itself consumes no master RNG.
    pub(in crate::sim) fn spawn_smoke_emitter(&mut self, x: i64, z: i64, alt: i64) {
        // 004a88d2 leaves every attitude and velocity lane unwritten - the
        // claimed slot keeps the previous occupant's residue throughout -
        // and does not touch the flipbook lanes either.
        let mut object = crate::object::Object {
            generation: 0,
            alive: true,
            behavior: crate::object::Behavior::Effect,
            unit: None,
            x,
            z,
            alt,
            // Constructor 004a88d2 writes flags byte 1. Invisibility is a
            // plot/render property, not a zero object-table allocation byte.
            flags: 1,
            damage: 0,
            // hp/spin/velocity lanes are previous-occupant residue -
            // zero on a virgin slot.
            hull: 0,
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
        if let Some((pitch, yaw, roll, rotor, velocity_x, velocity_z, velocity_y, hull)) =
            self.previous_dynamic_slot_lanes()
        {
            object.pitch = pitch;
            object.yaw = yaw;
            object.roll = roll;
            object.rotor = rotor;
            object.vx = velocity_x;
            object.vz = velocity_z;
            object.vy = velocity_y;
            object.hull = hull;
        }
        if let Some(id) = self.try_spawn_effect_object(object) {
            self.effect_role_lane.insert(id.index, EFFECT_ROLE_SMOKE_EMITTER);
        }
    }

    /// Persistent-fire constructor `004a9cd0`: on water it tail-jumps to the
    /// land/water explosion helper; on land it claims the object slot first,
    /// then consumes exactly two master RNG values for sound pitch/rate and
    /// lifetime while initializing the type-0xd FIRE object.
    pub(in crate::sim) fn spawn_persistent_fire_or_water(&mut self, x: i64, z: i64, alt: i64) {
        if self.terrain_is_water(x, z) {
            self.spawn_effect_object(crate::weapons::EffectKind::WetBoom, x, z, alt, false);
            // The water branch tail-joins land/water explosion helper
            // 004a863a, whose positional report for terrain attribute 0xf0+
            // is AX=0x402 (sound 4 WATEREXP.WAV, range class 2).
            self.debug_explosion_site_counts
                .entry("fire-water")
                .and_modify(|count| *count += 1)
                .or_insert(1);
            self.positional_sound_events.push(PositionalSoundEvent {
                spec: WATER_EXPLOSION_SOUND,
                x,
                z,
                alt,
                source: None,
            });
        } else {
            // Oracle constructor 004a9cd0 claims the object slot immediately
            // after the land/water branch and before either random draw. The
            // allocator's saturation path unwinds the constructor, so a full
            // table consumes no master RNG here.
            if !self.objects.can_claim_dynamic() {
                return;
            }
            let _sound_pitch_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            let life_bits = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
            // 004a9cd0 seeds y from the packed cell's raw height at the
            // parent position - direct_height_world already applies the
            // half-cell rounding offset internally, so no +0x40000 here.
            let terrain_alt = self
                .flight
                .as_ref()
                .map(|services| (services.terrain_height)(x as i32, z as i32) as i64)
                .unwrap_or(alt);
            let mut object = crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Effect,
                unit: None,
                x,
                z,
                alt: terrain_alt,
                // Type-0xd FIRE has no entry in the compact public
                // renderer encoding; the custom role is retained internally
                // and the interface gap is explicit. Its oracle template/constructor
                // still leaves a nonzero active flags byte for allocation.
                flags: 1,
                // DAT_00466d80 positional-audio activity byte. FIRE.AI's
                // template volume is 6 until the custom tick recomputes it.
                damage: 6,
                hull: 0,
                age: 0,
                vx: 0,
                vz: 0,
                vy: 0,
                pitch: 0,
                yaw: 0,
                roll: 0,
                rotor: 0,
                // Scale cell for FIRE: byte-exact 0x15555.
                blast_radius: FIRE_SCALE,
                dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
            };
            // The constructor writes pitch/roll to zero but leaves hp, yaw,
            // the 00488d80 spin lane, and the velocity lanes unwritten -
            // the claimed slot keeps the previous occupant's residue.
            if let Some((_pitch, yaw, _roll, rotor, velocity_x, velocity_z, velocity_y, hull)) =
                self.previous_dynamic_slot_lanes()
            {
                object.yaw = yaw;
                object.rotor = rotor;
                object.vx = velocity_x;
                object.vz = velocity_z;
                object.vy = velocity_y;
                object.hull = hull;
            }
            if let Some(id) = self.try_spawn_effect_object(object) {
                // The oracle keeps the flipbook frame at 00492d80 and the
                // randomized remaining lifetime at 0049cd80 - both slot
                // side-lanes, not the exported velocity lanes.
                self.effect_frame_lane.insert(id.index, 0);
                self.fire_life_lane
                    .insert(id.index, i64::from((life_bits & 255) + 240));
                self.effect_role_lane.insert(id.index, EFFECT_ROLE_FIRE);
            }
        }
    }

    /// Ground-wreck fire residue pair used by verb bodies that byte-exactly
    /// call both `004a9cd0` and `004a88d2`.
    pub(in crate::sim) fn spawn_fire_residue(&mut self, x: i64, z: i64, alt: i64) {
        self.spawn_persistent_fire_or_water(x, z, alt);
        self.spawn_smoke_emitter(x, z, alt);
    }

    /// Snapshot generation/occupancy for every fixed slot. Constructors are
    /// detected by generation changes rather than object identity because
    /// oracle retirement leaves residue objects in otherwise-vacant slots.
    pub(in crate::sim) fn constructor_slot_stamps(&self) -> Vec<(u32, bool)> {
        (0..crate::object::ORACLE_OBJECT_TABLE_SLOTS)
            .map(|index| {
                self.objects
                    .get_index(index as u32)
                    .map(|object| (object.generation, object.has_live_flags_byte()))
                    .unwrap_or((0, false))
            })
            .collect()
    }

    pub(in crate::sim) fn newly_constructed_slots(before_stamps: &[(u32, bool)], after_stamps: &[(u32, bool)]) -> Vec<u32> {
        after_stamps
            .iter()
            .enumerate()
            .filter_map(|(index, &(generation, occupied))| {
                let (old_generation, old_occupied) = before_stamps[index];
                (occupied && (!old_occupied || generation != old_generation))
                    .then_some(index as u32)
            })
            .collect()
    }
}
