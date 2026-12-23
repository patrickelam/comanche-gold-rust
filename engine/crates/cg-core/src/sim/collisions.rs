use super::*;
use crate::object::object_flags;

const LANDING_HORIZONTAL_MARGIN: i64 = cg_mission::position_units_for_feet(3);
const DECK_CENTERING_STEP: i32 = 4369;

/// The caseD in-verb `FUN_0044fccd` sweep result (004ac502), decided on
/// the subject's entry lanes at its own object-scan position.
pub(super) enum CaseDCollisionDecision {
    /// No cylinder overlap or penetration <= 0 - no response this tick.
    Miss,
    /// 004ac763: the gear underside sits strictly above the victim's
    /// type+0x9c top plane - the above-deck hover cue + centreing
    /// region. Application data is captured at scan time.
    AboveDeck {
        victim: u32,
        hdist: i64,
        sx: i64,
        sz: i64,
        vx: i64,
        vz: i64,
        vflags: u32,
        hradius: i64,
    },
    /// 004ac550: a Landable victim whose emitted-top region contains
    /// the helicopter - the deck seating + carrier-lane copy.
    Land { victim: u32, deck_alt: i64, vclass: i32 },
    /// 004ac67a..004ac761: momentum pushback (+ optional cadenced kick)
    /// applied inside the airframe arm before the §9.9 force adds.
    Push {
        hit: crate::helicopter_dynamics::CaseDObjectCollision,
        victim_pulse: i64,
    },
}

/// A caseD collision decision made in-turn on entry lanes, carried to
/// the post-loop for the parts the airframe arm cannot own. The push
/// variant leaves only a marker - its subject lanes already landed
/// inside `integrate_airframe_with_wind`.
pub(crate) enum DeferredCaseDCollision {
    /// The push/kick already ran inside the verb - the post-loop must
    /// not rescan this subject on post-integration lanes.
    Applied,
    /// Above-deck cue + centreing branch awaiting application.
    AboveDeck {
        victim: u32,
        hdist: i64,
        sx: i64,
        sz: i64,
        vx: i64,
        vz: i64,
        vflags: u32,
        hradius: i64,
    },
    /// Deck seating awaiting application.
    Land { victim: u32, deck_alt: i64, vclass: i32 },
}

impl Sim {
    /// The single-subject half of `resolve_helicopter_object_collisions`
    /// as the oracle runs it inside caseD: `FUN_0044fccd` sweeps live
    /// mid-pass victim lanes against the subject's entry coordinates
    /// (004ac502), and the first penetration>0 hit selects exactly one branch -
    /// above-deck hover, deck seat, or momentum push. `gear_offset` is
    /// the aa348 underside lane the arm will hold this tick.
    pub(super) fn case_d_collision_scan(
        &self,
        subject_index: u32,
        subject_x: i64,
        subject_z: i64,
        subject_alt: i64,
        gear_offset: i64,
    ) -> CaseDCollisionDecision {
        let Some(subject) = self.objects.get_index(subject_index) else {
            return CaseDCollisionDecision::Miss;
        };
        let subject_profile = self.collision_profile_at(subject_index, subject);
        for (victim_index, candidate) in self.objects.iter_indexed() {
            if victim_index == subject_index {
                continue;
            }
            if !(candidate.alive
                && candidate.is_collidable()
                && matches!(
                    candidate.behavior,
                    crate::object::Behavior::Structure
                        | crate::object::Behavior::Vehicle
                        | crate::object::Behavior::Helicopter
                        | crate::object::Behavior::FixedWing
                ))
            {
                continue;
            }
            let victim_profile = self.collision_profile_at(victim_index, candidate);
            let victim_class = self.object_class_at(victim_index, candidate);
            let delta_x = i64::from(position_delta32(subject_x, candidate.x));
            let delta_z = i64::from(position_delta32(subject_z, candidate.z));
            let delta_y = i64::from(position_delta32(subject_alt, candidate.alt));
            let Some(scan_class) =
                collision_cylinder_hit(delta_x, delta_z, delta_y, subject_profile, victim_profile, true)
            else {
                continue;
            };
            let horizontal_distance = octagonal_hdist(delta_x, delta_z);
            // The caller-owned penetration layer reuses the exact
            // magnitude returned in ECX by vector-angle 00453c63.
            let vector_magnitude =
                i64::from(oracle_vector_magnitude(delta_x as i32, delta_z as i32));
            let penetration =
                victim_profile.coarse_radius + subject_profile.coarse_radius - vector_magnitude;
            if penetration <= 0 {
                continue;
            }
            // Byte-decoded vertical split (004ac515..004ac52b): gear
            // underside strictly above the victim's type+0x9c top plane
            // leaves the impact path for the hover cue.
            let victim_top = candidate.alt + victim_profile.upper_extent;
            let underside = subject_alt + gear_offset;
            if underside > victim_top {
                return CaseDCollisionDecision::AboveDeck {
                    victim: victim_index,
                    hdist: horizontal_distance,
                    sx: subject_x,
                    sz: subject_z,
                    vx: candidate.x,
                    vz: candidate.z,
                    vflags: candidate.flags,
                    hradius: victim_profile.horizontal_radius,
                };
            }
            if candidate.is_landable()
                && horizontal_distance + LANDING_HORIZONTAL_MARGIN <= victim_profile.horizontal_radius
            {
                return CaseDCollisionDecision::Land {
                    victim: victim_index,
                    deck_alt: victim_top - gear_offset,
                    vclass: victim_class,
                };
            }
            let bearing = crate::helicopter_dynamics::oracle_vector_angle(delta_x as i32, delta_z as i32);
            // Damage gate (004ac6ba..004ac6ca): shallow contacts impulse
            // only; deep overlap + master `tick&3==0` kicks. 0x449b18 is
            // the post-increment object-phase master tick, hence +1.
            let damaging = penetration >= victim_profile.coarse_radius / 2 && (self.tick + 1) & 3 == 0;
            let impulse_penetration = if damaging { penetration.wrapping_mul(2) } else { penetration };
            let impulse = ((impulse_penetration as u64) >> 10) as i32;
            return CaseDCollisionDecision::Push {
                hit: crate::helicopter_dynamics::CaseDObjectCollision {
                    victim_index: victim_index,
                    push_x: signed_high_product(impulse, crate::flight::oracle_sin(bearing)),
                    push_z: signed_high_product(impulse, crate::flight::oracle_cos(bearing)),
                    damaging,
                    scan_vclass: scan_class as i32,
                    subject_pulse: self.modified_hull_damage(subject_index, 2),
                },
                victim_pulse: self.modified_hull_damage(victim_index, 2),
            };
        }
        CaseDCollisionDecision::Miss
    }

    /// caseD's second `aa640` writer (004ac4xx object-overlap path). After
    /// the centre terrain probe stores `aa640`, the oracle runs the
    /// object-collision query (`FUN_0044fccd`/`FUN_0044fda0`) inside the same
    /// helicopter tick and, when the subject overlaps a collidable victim
    /// whose type+0x9c top plane lies at or below the subject origin,
    /// replaces `aa640` with the vertical gap above that top surface
    /// (`delta_y - victim.type+0x9c`). The stabilised collective controller reads
    /// the rewritten lane through aa640/aa668 on the following tick, so
    /// flying over a tall structure or unit silently resets the clearance
    /// history the position/velocity terms act on.
    ///
    /// Scan positions are the mid-tick lanes the oracle sees inside caseD:
    /// the subject's caseD-entry coordinates (pre-integration) and the
    /// pre-integration snapshot rows for every victim slot, identical
    /// timing to the neighbouring collision scan rather than the
    /// post-loop phase. `None` means the terrain clearance stands.
    pub(super) fn case_d_overlap_clearance(
        &self,
        subject_index: u32,
        subject: &crate::object::Object,
        entry_x: i64,
        entry_z: i64,
        entry_alt: i64,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) -> Option<i64> {
        let subject_profile = self.collision_profile_at(subject_index, subject);
        // The oracle sweep calls the pair test for every candidate in its
        // x-window and the caseD consumer reads the register state left by
        // the last qualifying pair, so the last hit in scan order wins.
        let mut clearance = None;
        for &(victim_index, victim_x, victim_z, victim_alt, victim_behavior, victim_flags) in collision_snapshot {
            if victim_index == subject_index || victim_flags & object_flags::COLLIDABLE == 0 {
                continue;
            }
            if !matches!(
                victim_behavior,
                crate::object::Behavior::Structure
                    | crate::object::Behavior::Vehicle
                    | crate::object::Behavior::Helicopter
                    | crate::object::Behavior::FixedWing
            ) {
                continue;
            }
            let Some(victim_object) = self.objects.get_index(victim_index) else {
                continue;
            };
            let victim_profile = self.collision_profile_at(victim_index, victim_object);
            let delta_x = i64::from(position_delta32(entry_x, victim_x));
            let delta_z = i64::from(position_delta32(entry_z, victim_z));
            let delta_y = i64::from(position_delta32(entry_alt, victim_alt));
            if collision_cylinder_hit(delta_x, delta_z, delta_y, subject_profile, victim_profile, true).is_none() {
                continue;
            }
            let over_top = delta_y - victim_profile.upper_extent;
            if over_top >= 0 {
                clearance = Some(over_top);
            }
        }
        clearance
    }

    /// Post-object-loop helicopter/object collision phase. The scan and
    /// response ordering are oracle behavior; this method is an extraction
    /// boundary only.
    pub(super) fn resolve_helicopter_object_collisions(
        &mut self,
        player_id: Option<ObjectId>,
        oracle: Option<crate::replay::OracleControlFrame>,
        player_frames: Option<&[crate::replay::OracleControlFrame]>,
        collisions_enabled: bool,
    ) {
        // ---- Helicopter/object collision (collision spec §4.2/§4.3).
        // Buildings, hangars, ships and vehicles are OBJECT obstacles - the
        // scan runs per helicopter, terminates on the first victim in scan
        // order, applies the horizontal momentum pushback impulse
        // proportional to (2*penetration)>>10 through the collision bearing, and the
        // fixed cadenced damage of 2 hull per pulse. Response is entirely
        // caller-owned; when collisions are disabled the helicopter flies
        // through objects untouched.
        if collisions_enabled {
            let hover_hold_active = oracle
                .map(|frame| frame.hover_hold())
                .unwrap_or_else(|| {
                    self.flight
                        .as_ref()
                        .map(|services| {
                            services.tuning.assists.hover_hold
                                || services.tuning.flight_model == crate::config::FlightModel::Easy
                        })
                        .unwrap_or(false)
                });
            // Type-record geometry (collision-spec §§1.3/6): the effective
            // volume is the strict +0xa8 radius-cube prefilter intersected
            // with the upright octagonal cylinder whose horizontal radius is
            // type+0x90 and whose vertical interval is type+0x98/+0x9c. This
            // finite lower interval is essential for bridges: the old
            // behavior-radius top-only gate extended downward forever.
            // Subject gate (collision spec §4.2, byte-verified): the
            // object-neighbor collision scan 0044fccd is dispatched as a
            // behavior verb only from caseD - the player-helicopter path
            // (call site 004ac502 inside ai_behavior_core 004aaaef). A full
            // e8 call-site sweep finds no caller in the NPC HELO behavior
            // region, so NPC helicopters are never scan subjects and never
            // receive the momentum push below; they remain valid victims.
            // The lane test is the same player-slots/player_id lookup the
            // response bodies below use for `is_player_subject`.
            let case_d_subject = |subject_index: u32| {
                player_id.map(|id| id.index) == Some(subject_index)
                    || self
                        .player_slots
                        .iter()
                        .any(|lane| lane.object.map(|entry| entry.index) == Some(subject_index))
            };
            let subjects: Vec<(u32, i64, i64, i64, i64, CollisionProfile)> = self
                .objects
                .iter_indexed()
                .filter(|(index, candidate)| {
                    candidate.alive
                        && candidate.behavior == crate::object::Behavior::Helicopter
                        && case_d_subject(*index)
                })
                .map(|(index, candidate)| (index, candidate.x, candidate.z, candidate.alt, candidate.dynamics.gear_offset as i64, self.collision_profile_at(index, candidate)))
                .collect();
            let victims: Vec<(u32, i64, i64, i64, u32, CollisionProfile, i32)> = self
                .objects
                .iter_indexed()
                .filter(|(_, candidate)| {
                    candidate.alive
                        && candidate.is_collidable()
                        && matches!(
                            candidate.behavior,
                            crate::object::Behavior::Structure
                                | crate::object::Behavior::Vehicle
                                | crate::object::Behavior::Helicopter
                                | crate::object::Behavior::FixedWing
                        )
                })
                .map(|(index, candidate)| {
                    (index, candidate.x, candidate.z, candidate.alt, candidate.flags, self.collision_profile_at(index, candidate), self.object_class_at(index, candidate))
                })
                .collect();
            let mut impacts: Vec<(u32, u32, i64, u32, bool, i64, i64)> = Vec::new();
            let mut landings: Vec<(u32, u32, i64, i32)> = Vec::new();
            // Decisions already made in-turn on entry lanes (the player's
            // `call 0044fccd` at 004ac502): their push/kick half ran inside
            // the airframe arm, so the stale-lane rescan below skips them -
            // post-integration positions could see a different first hit.
            let deferred = std::mem::take(&mut self.deferred_case_d_collisions);
            let resolved: std::collections::BTreeSet<u32> = deferred
                .iter()
                .map(|(subject_index, _)| *subject_index)
                .collect();
            for (subject_index, decision) in deferred {
                match decision {
                    DeferredCaseDCollision::Applied => {}
                    DeferredCaseDCollision::Land {
                        victim: victim_index,
                        deck_alt,
                        vclass: victim_class,
                    } => {
                        landings.push((subject_index, victim_index, deck_alt, victim_class));
                    }
                    DeferredCaseDCollision::AboveDeck {
                        victim: victim_index,
                        hdist: horizontal_distance,
                        sx: subject_x,
                        sz: subject_z,
                        vx: victim_x,
                        vz: victim_z,
                        vflags: victim_flags,
                        hradius: horizontal_radius,
                    } => {
                        self.apply_above_deck_hover(
                            subject_index,
                            subject_x,
                            subject_z,
                            victim_index,
                            victim_x,
                            victim_z,
                            victim_flags,
                            horizontal_distance,
                            horizontal_radius,
                            player_id,
                            player_frames,
                            hover_hold_active,
                        );
                    }
                }
            }
            for &(subject_index, subject_x, subject_z, subject_alt, gear_offset, subject_profile) in &subjects {
                if resolved.contains(&subject_index) {
                    continue;
                }
                for &(victim_index, victim_x, victim_z, victim_alt, victim_flags, victim_profile, victim_class) in &victims {
                    if victim_index == subject_index {
                        continue;
                    }
                    let delta_x = i64::from(position_delta32(subject_x, victim_x));
                    let delta_z = i64::from(position_delta32(subject_z, victim_z));
                    let delta_y = i64::from(position_delta32(subject_alt, victim_alt));
                    let Some(scan_class) = collision_cylinder_hit(delta_x, delta_z, delta_y, subject_profile, victim_profile, true) else {
                        continue;
                    };
                    // The scan's aircraft positive-vertical shortcut defers
                    // top clearance to the helicopter caller. A higher
                    // underside is not rejected here: caseD uses that state
                    // for the hover-hold landing cue, while underside at or
                    // below victim type+0x9c enters the seating/crash tests.
                    // Caller-owned second coarse validation layer (§4.3):
                    // reject outside the sum of the per-object +0xa8 radii;
                    // penetration is positive on contact.
                    let horizontal_distance = octagonal_hdist(delta_x, delta_z);
                    // The caller-owned penetration layer reuses the exact
                    // magnitude returned in ECX by vector-angle 00453c63,
                    // not the narrow-phase unhalved octagonal distance.
                    let vector_magnitude = i64::from(oracle_vector_magnitude(delta_x as i32, delta_z as i32));
                    let penetration = victim_profile.coarse_radius + subject_profile.coarse_radius - vector_magnitude;
                    if penetration <= 0 {
                        continue;
                    }
                    // Byte-decoded vertical split (collision spec §4.2):
                    // if the gear underside is strictly above victim type+0x9c,
                    // caseD leaves the impact path immediately for any victim
                    // type. Only then does it test Landable/hover-hold state
                    // for the landing cue and centreing assist.
                    let victim_top = victim_alt + victim_profile.upper_extent;
                    let underside = subject_alt + gear_offset;
                    if underside > victim_top {
                        self.apply_above_deck_hover(
                            subject_index,
                            subject_x,
                            subject_z,
                            victim_index,
                            victim_x,
                            victim_z,
                            victim_flags,
                            horizontal_distance,
                            victim_profile.horizontal_radius,
                            player_id,
                            player_frames,
                            hover_hold_active,
                        );
                        break;
                    }
                    // Landable object-top contact: a victim carrying the .AI
                    // Landable bit 0x08, with the helicopter inside the emitted
                    // octagonal-distance + 0x3ffff <= type+0x90 region, seats
                    // instead of following the crash path. There is no extra
                    // near-deck tolerance after the underside reaches the top.
                    if victim_flags & object_flags::LANDABLE != 0 {
                        let inside_top_region = horizontal_distance + LANDING_HORIZONTAL_MARGIN <= victim_profile.horizontal_radius;
                        if inside_top_region {
                            landings.push((subject_index, victim_index, victim_top - gear_offset, victim_class));
                            break;
                        }
                    }
                    let bearing = crate::helicopter_dynamics::oracle_vector_angle(delta_x as i32, delta_z as i32);
                    // Damage gate (§4.3): shallow contacts impulse only.
                    // DAT_00449b18 is the post-increment object-phase master
                    // tick; this sim increments at the tail, hence +1.
                    let damaging = penetration >= victim_profile.coarse_radius / 2 && (self.tick + 1) & 3 == 0;
                    impacts.push((subject_index, victim_index, penetration, bearing, damaging, victim_alt, scan_class));
                    // First-hit scan termination - no nearest-victim search,
                    // no victim list accumulation.
                    break;
                }
            }
            // Object-support landing response (§4.2): the helicopter is set
            // onto the victim's top plane - underside exactly on the deck -
            // and inherits the supporting object's velocity components.
            // Because the scan reruns every tick, gravity's per-tick pull is
            // reseated while the contact persists, so the helicopter rests
            // on the deck; positive lift breaks the contact naturally.
            for (subject_index, victim_index, deck_alt, victim_class) in landings {
                let (victim_vx, victim_vz, victim_roll, victim_pitch, victim_yaw_rate) = self
                    .objects
                    .get_index(victim_index)
                    .map(|victim| {
                        (
                            victim.vx,
                            victim.vz,
                            victim.roll,
                            victim.pitch,
                            victim.dynamics.yaw_rate as u32,
                        )
                    })
                    .unwrap_or((0, 0, 0, 0, 0));
                if let Some(subject) = self.objects.get_mut_index(subject_index) {
                    // Byte-exact seating writes (004ac550-004ac675): no
                    // horizontal-position copy and no victim vertical velocity.
                    // The oracle applies them inside caseD BEFORE position
                    // integration, so a tick whose lift term turns vertical
                    // velocity positive integrates upward past the deck and
                    // the contact breaks on the next tick's scan. This host
                    // defers the writes to the post-loop; clamping upward
                    // only reproduces the oracle end-of-tick state exactly -
                    // the deck is a floor, never a magnet. A hard pin here
                    // reseats the integrated altitude every tick and strands
                    // the helicopter on the pad permanently.
                    if subject.alt < deck_alt {
                        subject.alt = deck_alt;
                    }
                    subject.roll = victim_roll;
                    subject.pitch = victim_pitch.wrapping_sub(cg_mission::oracle_angle_degrees(4));
                    subject.yaw = subject.yaw.wrapping_sub(victim_yaw_rate);
                    subject.vx = victim_vx;
                    subject.vz = victim_vz;
                    // Control then enters the normal landing-impact block.
                    // That block absorbs downward velocity rather than copying
                    // the victim's vertical lane; upward velocity is preserved.
                    if subject.vy < 0 {
                        subject.vy = 0;
                    }
                }
                // FARP depot resupply (004ac5dc): class-6 support objects
                // service at most one weapon family every eighth master tick
                // while the player remains seated. The cascade and widths are
                // owned by WeaponStores::oracle_farp_service. Multiplayer services
                // the seated subject's own lane stores, not the local lane's.
                let subject_lane = self
                    .player_slots
                    .iter()
                    .position(|lane| lane.object.map(|entry| entry.index) == Some(subject_index));
                let is_player_subject = subject_lane.is_some()
                    || player_id.map(|id| id.index) == Some(subject_index);
                if victim_class == 6
                    && is_player_subject
                    && (((self.tick + 1) ^ i64::from(subject_index)) & 7) == 0
                {
                    let serviced = match subject_lane {
                        Some(lane) => {
                            let capacity = self.player_slots[lane].weapon_capacity;
                            self.player_slots[lane]
                                .weapons
                                .oracle_farp_service(&capacity)
                        }
                        None => self.weapons.oracle_farp_service(&self.weapon_capacity),
                    };
                    if serviced {
                        self.rearm_service_pulse = true;
                        if let Some(lane) = subject_lane {
                            if let Some(pulse) = self.player_rearm_service_pulses.get_mut(lane) {
                                *pulse = true;
                            }
                        }
                    }
                }
            }
            for (subject_index, victim_index, penetration, bearing, damaging, _victim_alt, scan_class) in impacts {
                // Momentum impulse: penetration doubles only inside the
                // damage-pulse branch, then shifts unsigned by ten. The trig
                // multiplies are raw signed-imul high dwords (no fmul31
                // doubling) through the exact vector-angle result.
                let impulse_penetration = if damaging { penetration.wrapping_mul(2) } else { penetration };
                let impulse = ((impulse_penetration as u64) >> 10) as i32;
                let push_x = i64::from(signed_high_product(impulse, crate::flight::oracle_sin(bearing)));
                let push_z = i64::from(signed_high_product(impulse, crate::flight::oracle_cos(bearing)));
                // Lobby modifiers scale the fixed cadenced pulse per
                // participant before either damage body below consumes it.
                let subject_pulse = self.modified_hull_damage(subject_index, 2);
                let victim_pulse = self.modified_hull_damage(victim_index, 2);
                if let Some(subject) = self.objects.get_mut_index(subject_index) {
                    subject.vx += push_x;
                    subject.vz += push_z;
                    if damaging {
                        // Fixed cadenced damage pulse: player hull -2, and
                        // the aa500 stability/system slot reduced by the scan's
                        // preserved vertical class.
                        subject.hull -= subject_pulse;
                        subject.damage += subject_pulse;
                        if let Some(unit) = subject.unit {
                            if unit.0 < 64 {
                                self.unit_attacked[unit.0 as usize] = 1;
                            }
                        }
                        subject.dynamics.stability_health -= scan_class as i32;
                        // Contact feedback yaw-rate kick from the damage body.
                        subject.dynamics.yaw_rate = 1 << 24;
                    }
                }
                if damaging {
                    // The victim is damaged through the same body with the
                    // attacker's payload temporarily 2. Both participants go
                    // through the central damage body, whose final side effect
                    // is to reload the victim countdown cell to one.
                    if let Some(victim) = self.objects.get_mut_index(victim_index) {
                        victim.hull -= victim_pulse;
                        victim.damage += victim_pulse;
                        if let Some(unit) = victim.unit {
                            if unit.0 < 64 {
                                self.unit_attacked[unit.0 as usize] = 1;
                            }
                        }
                    }
                    self.force_damage_countdown(subject_index);
                    self.force_damage_countdown(victim_index);
                }
            }
        }
    }

    /// Above-deck hover branch (004ac763): gear underside strictly above
    /// the victim's type+0x9c top plane. When the victim is Landable,
    /// the subject's hover-hold is engaged, and the deck is wide enough,
    /// caseD feeds the landing cue and steps the helicopter ±0x1111
    /// toward the deck centre. The scan-captured lanes are supplied by
    /// the caller - entry lanes for in-turn decisions, live rows for
    /// the post-loop rescan.
    #[allow(clippy::too_many_arguments)]
    fn apply_above_deck_hover(
        &mut self,
        subject_index: u32,
        subject_x: i64,
        subject_z: i64,
        _victim_index: u32,
        victim_x: i64,
        victim_z: i64,
        victim_flags: u32,
        horizontal_distance: i64,
        horizontal_radius: i64,
        player_id: Option<ObjectId>,
        player_frames: Option<&[crate::replay::OracleControlFrame]>,
        hover_hold_active: bool,
    ) {
        // Every player slot's helicopter is a player subject:
        // its lane's packed record supplies that subject's own
        // hover-hold level, while non-slotted subjects keep the
        // tuning/oracle flag above. The lane-resolved cue is HUD
        // presentation output; the legacy workspace scalar remains bound to
        // the local slot for single-player and mirror-mode consumers.
        let subject_lane = self
            .player_slots
            .iter()
            .position(|lane| lane.object.map(|entry| entry.index) == Some(subject_index));
        let subject_hover_hold = subject_lane
            .and_then(|lane| player_frames.and_then(|frames| frames.get(lane)))
            .map(|frame| frame.hover_hold())
            .unwrap_or(hover_hold_active);
        let is_player_subject =
            subject_lane.is_some() || player_id.map(|id| id.index) == Some(subject_index);
        let is_local_subject = if self.player_slots.is_empty() {
            player_id.map(|id| id.index) == Some(subject_index)
        } else {
            subject_lane == Some(self.local_player_slot as usize)
        };
        if victim_flags & object_flags::LANDABLE != 0
            && subject_hover_hold
            && is_player_subject
            && horizontal_radius > LANDING_HORIZONTAL_MARGIN
        {
            // HUD landing-cue contact facts (caseD feeding
            // 004aeec2/004ad730): the denominator is victim
            // type+0x90 minus 0x3ffff and the numerator is the
            // collision scan's octagonal horizontal distance.
            // Once contact seats the helicopter, the per-tick
            // zeroing of aa7b2 makes the circle disappear.
            let effective_radius = horizontal_radius - LANDING_HORIZONTAL_MARGIN;
            let cue = LandingCue {
                horizontal_distance: horizontal_distance.max(0) as u32,
                effective_radius: effective_radius as u32,
            };
            if let Some(lane) = subject_lane {
                if let Some(lane_cue) = self.player_landing_cues.get_mut(lane) {
                    *lane_cue = Some(cue);
                }
            }
            if is_local_subject {
                self.landing_cue = Some(cue);
            }
            // caseD's hover-hold assist then applies the
            // sign-selected ±0x1111 centreing correction in
            // both horizontal position lanes. The xor form is
            // intentionally asymmetric: negative wrapped deltas
            // step by -0x1112, positive or zero deltas by +0x1111.
            let xstep = ((((victim_x - subject_x) as i32) >> 31) ^ DECK_CENTERING_STEP) as i64;
            let zstep = ((((victim_z - subject_z) as i32) >> 31) ^ DECK_CENTERING_STEP) as i64;
            if let Some(subject) = self.objects.get_mut_index(subject_index) {
                subject.x = wrapped_position_add(subject.x, xstep);
                subject.z = wrapped_position_add(subject.z, zstep);
            }
        }
    }
}
