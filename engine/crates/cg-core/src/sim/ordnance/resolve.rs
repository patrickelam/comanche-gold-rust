use super::*;

impl Sim {
    /// Drain one emitting object's deferred ordnance tails at its own scan
    /// point. The oracle `004aa0fd` hit tail - positional sound, victim
    /// damage, and the surviving-aircraft feedback draws - runs inside the
    /// emitting object's ascending-scan turn: the RNG ledger shows the
    /// effect-sound, feedback-sound, and stability draws interleaved per
    /// emitter rather than batched after the object loop. The same holds
    /// for `004a92c2` terrain-impact reports.
    pub(in crate::sim) fn resolve_scan_point_ordnance_tails(
        &mut self,
        emitter_index: u32,
        projectile_hits: &mut Vec<ProjectileHit>,
        ground_impacts: &mut Vec<GroundImpact>,
    ) {
        let mut hit_index = 0;
        while hit_index < projectile_hits.len() {
            if projectile_hits[hit_index].13 == emitter_index {
                let hit = projectile_hits.remove(hit_index);
                self.apply_projectile_hit_tail(hit);
            } else {
                hit_index += 1;
            }
        }
        let mut impact_index = 0;
        while impact_index < ground_impacts.len() {
            if ground_impacts[impact_index].5 == emitter_index {
                let impact = ground_impacts.remove(impact_index);
                self.apply_ground_impact_tail(impact);
            } else {
                impact_index += 1;
            }
        }
    }

    /// Resolve ordnance hit records left after the per-emitter scan-point
    /// drains - a fallback for emitters that never received an object-loop
    /// turn. In-order drain preserving the previous post-pass semantics.
    pub(in crate::sim) fn resolve_projectile_hits(
        &mut self,
        projectile_hits: Vec<ProjectileHit>,
    ) {
        for hit in projectile_hits {
            self.apply_projectile_hit_tail(hit);
        }
    }

    /// Oracle `004aa0fd`: one hit record's tail - the pending retire
    /// (`004aa0ba` flags-byte clear), momentum transfer, victim damage, and
    /// the surviving-aircraft feedback draws.
    fn apply_projectile_hit_tail(
        &mut self,
        hit: ProjectileHit,
    ) {
        {
            let (target_index, victim_x, victim_z, victim_alt, payload, projectile_vx, projectile_vy, projectile_vz, ordnance_behavior, projectile_x, projectile_z, projectile_alt, attacker_owner, projectile_index) = hit;
            let local_player_index = self.player.map(|id| i64::from(id.index));
            // Guided-missile object impact byte order: `mov [42e1f0],5` then
            // five 004386d1 CHUNK constructors (six master-RNG draws each),
            // then victim velocity transfer, then the one-draw typed effect
            // spawn, then the direct victim-damage tail. The burst sites are
            // 004a90fd (STINGER class, effect kind 0xb) and 004a9503/004a98c3
            // (HELL/Sidewinder class, effect kind 9) - unconditional on a
            // non-owner neighbor hit, nonfatal victims included. Inside
            // 004386d1 the parent is the projectile itself (esi=edi), so the
            // fragments inherit the missile's stored endpoint position and
            // full velocity, never the victim's, and their DAT_0048ad80
            // owner-link lane holds the missile's index. The rocket verb
            // (004a9adc family) transfers momentum sar 4 with no chunk
            // burst, and the BULL/TOSS impact tails differ again.
            // Both constructor families run inside the dying projectile's
            // own ascending-scan turn - they are queued as `ScanPointCtor`
            // ops at the hit site and drained at the emitter's scan point,
            // so only the non-constructing work remains here.
            let pre_hit = self.objects.get_index(target_index).map(|target| {
                (target.hull, target.behavior, target.yaw)
            });
            let transfer_shift = match ordnance_behavior {
                // Oracle rocket-impact momentum transfer (spec §9.5c):
                // the victim receives the rocket's velocity sar 4.
                crate::object::Behavior::Projectile => 4,
                // HELL/Sidewinder/Stinger object impacts transfer the
                // missile velocity sar 5 (1/32) per axis.
                crate::object::Behavior::Hellfire | crate::object::Behavior::Stinger => 5,
                _ => 0,
            };
            if transfer_shift != 0 {
                if let Some(target) = self.objects.get_mut_index(target_index) {
                    target.vx += projectile_vx >> transfer_shift;
                    target.vy += projectile_vy >> transfer_shift;
                    target.vz += projectile_vz >> transfer_shift;
                }
            }

            // Object-impact effect types (guided-weapons-spec truth table):
            // rockets and Stingers burst as type 0xb AIRBOOM, Hellfires and
            // Sidewinders as type 9 NUKEBOOM. Only the HELL/Sidewinder path
            // byte-verifiably writes tick vector `004acbce` onto the spawned
            // explosion. The typed-effect constructor copies the source
            // projectile position, not the victim centre. The spawn itself
            // now runs at the dying object's scan point via `ScanPointCtor`;
            // this deferred tail keeps only the positional report and the
            // damage body.
            let has_impact_effect = matches!(
                ordnance_behavior,
                crate::object::Behavior::Projectile
                    | crate::object::Behavior::Hellfire
                    | crate::object::Behavior::Stinger
            );
            if has_impact_effect {
                // Template-indexed effect spawner 004a86dc plays packed sound
                // AX=0x600 through positional helper 0040db62 before object
                // allocation - the object-impact report is a positional
                // one-shot (sound 6 EXPLODE.WAV, range class 0) at the
                // effect construction position.
                self.debug_explosion_site_counts
                    .entry("impact-object")
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
                self.positional_sound_events.push(PositionalSoundEvent {
                    spec: LAND_EXPLOSION_SOUND,
                    x: projectile_x,
                    z: projectile_z,
                    alt: projectile_alt,
                    source: None,
                });
            }

            // Oracle FUN_004aa0fd enters through helper 004aa0ba, which
            // writes `byte [edi+0x4452e0],0` - the projectile's flags byte
            // is zeroed only now, after the debris burst and typed-effect
            // constructors already claimed their slots. 004aa0ba also
            // stashes the projectile's owner link into DAT_004a7d88 for
            // the fatal-owner lane below and clears the launcher's
            // missile back-link; both are modeled at the missile's own
            // behavior-tail cleanup the same tick.
            // Ordnance whose kill-self already ran inside its own scan turn
            // (the debris `004a86a0` path and the rocket/hellfire hit arms)
            // may have had its freed slot claimed by a scan-point
            // constructor before this drain - a live occupant is a reclaim,
            // not the recorded projectile, and must not inherit the clear.
            if let Some(projectile) = self.objects.get_mut_index(projectile_index) {
                if !projectile.alive && projectile.has_live_flags_byte() {
                    projectile.retire_kill_self();
                }
            }
            // Oracle FUN_004aa0fd semantics: projectile hitpoints are the
            // damage payload; the target's hull counts down and exact
            // equality kills. `damage` accumulates for INTACT triggers. This
            // direct-damage tail runs after the debris/effect constructors.
            if let Some((pre_hit_hull, _victim_behavior, victim_yaw)) = pre_hit {
                // Lobby modifiers scale the payload once at the damage
                // body's entry so hull loss, accumulated `damage`, and the
                // directional subsystem pulse share the scaled value.
                let payload = self.modified_hull_damage(target_index, payload);
                // Oracle damage applicator `004aa0fd` calls the
                // surviving-victim feedback routine `004aaa49` only when the
                // payload does not kill (`jbe` after the hull subtraction)
                // and the victim's raw slot index is below ten - the
                // low-slot aircraft band - a slot-index test, not a
                // behavior-type test.
                let directional = payload < pre_hit_hull && target_index < 10;
                // Surviving-aircraft feedback routine 004aaa49 runs the
                // positional helper 0040db62 first - packed AX=0x1102
                // (sound 0x11, class 2) at the victim - which consumes one
                // master-RNG pitch draw at entry, then draws again for the
                // 1/8 stability branch consumed by apply_directional_hit.
                let directional_random = if directional {
                    self.positional_sound_events.push(PositionalSoundEvent {
                        spec: AIRCRAFT_HIT_FEEDBACK_SOUND,
                        x: victim_x,
                        z: victim_z,
                        alt: victim_alt,
                        source: None,
                    });
                    let _hit_report_pitch =
                        cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                    Some(cg_mission::ai::advance_oracle_rng(&mut self.wind.rng))
                } else {
                    None
                };
                if let Some(target) = self.objects.get_mut_index(target_index) {
                    if let Some(unit) = target.unit {
                        if unit.0 < 64 {
                            self.unit_attacked[unit.0 as usize] = 1;
                        }
                    }
                    // Oracle central damage body 004aa0ab: a victim whose
                    // hitpoint cell is already nonpositive is inert to later
                    // damage and does not have its fatal owner lane overwritten.
                    if pre_hit_hull > 0 {
                        target.hull -= payload;
                        target.damage += payload;
                        if target.hull <= 0 {
                            // The victim-indexed owner lane is updated when the
                            // hit becomes fatal, then the death verb consumes
                            // that lane whenever bookkeeping actually runs.
                            self.fatal_damage_sources.insert(
                                object_key(target_index, target.generation),
                                attacker_owner,
                            );
                            // Central damage body `004aa0ab` sets
                            // `DAT_00462c19` only when the fatal attacker owner
                            // is the local player object slot (`DAT_004a7d8c`).
                            if Some(attacker_owner) == local_player_index {
                                self.music_player_kill_latch = true;
                            }
                        }
                    }
                    // Damage-model spec §4.2: a surviving victim in a low
                    // object slot (aircraft) receives direction-dependent
                    // subsystem damage - front hits reduce avionics, side
                    // hits the main rotor, rear hits the engine, payload
                    // scaled ceil(payload/2). Death is payload >= original
                    // hull; anything less survives.
                    if directional {
                        if let Some(random_bits) = directional_random {
                            // Victim-to-attacker bearing through byte-exact
                            // 00453c63: x in ECX, z in EAX, no binary-search or
                            // physical-forward basis conversion.
                            let bearing = crate::helicopter_dynamics::oracle_vector_angle(
                                (projectile_x - victim_x) as i32,
                                (projectile_z - victim_z) as i32,
                            );
                            crate::helicopter_dynamics::apply_directional_hit(
                                &mut target.dynamics,
                                victim_yaw,
                                bearing,
                                payload as i32,
                                random_bits,
                            );
                        }
                    }
                }
            }
            // The oracle damage applicator reloads countdown to one after
            // applying payload, irrespective of whether this hit was fatal -
            // but strictly inside its hitpoint-positive gate (004aa0ab: the
            // DAT_0049cd80 victim-countdown store is skipped entirely when
            // the victim's hitpoint cell was already nonpositive). Ordnance
            // hitting an already-dead victim therefore cannot retrigger the
            // victim's destruction zero-count burst or collapse cadence.
            if pre_hit.map(|(hull, _, _)| hull > 0).unwrap_or(false) {
                self.force_damage_countdown(target_index);
            }
        }
    }

    /// Resolve ground-impact records left after the per-emitter scan-point
    /// drains - a fallback for emitters that never received an object-loop
    /// turn. BULL terrain effects are constructed inside the object scan
    /// before projectile retirement and never enter this queue.
    pub(in crate::sim) fn resolve_ground_impacts(
        &mut self,
        ground_impacts: Vec<GroundImpact>,
    ) {
        for impact in ground_impacts {
            self.apply_ground_impact_tail(impact);
        }
    }

    /// Oracle `004a92c2`: one terrain-impact record's tail - the positional
    /// land/water explosion report and the pending `004aa0ba` retire.
    fn apply_ground_impact_tail(
        &mut self,
        impact: GroundImpact,
    ) {
        {
            let (x, z, alt, impact_behavior, _attacker_owner, projectile_index) = impact;
            // Terrain impacts are land explosions - oracle effect slot 2
            // (DIRTBOOM; the water alternative WETBOOM at slot 3 is selected
            // by terrain byte, which the prototype terrain probe does not
            // yet expose). HELL/Sidewinder terrain impacts use the type-9
            // NUKEBOOM effect and explicitly install the blast-pulse tick.
            // Rocket/Stinger terrain impacts use the ordinary land/water
            // explosion spawn `004a863a`; that spawn does not itself install
            // blast behavior, so those explosions are visual-only. The spawn
            // itself runs at the dying object's scan point via
            // `ScanPointCtor::LandExplosion`; only the positional report and
            // the deferred kill-self byte clear remain here.
            let hell = impact_behavior == crate::object::Behavior::Hellfire;
            // The HELL/Sidewinder type-9 spawn enters template-indexed
            // spawner 004a86dc (packed sound AX=0x600); the ordinary
            // land/water spawn 004a863a selects AX=0x600 on land and AX=0x402
            // on terrain attribute 0xf0+. Both play through positional
            // helper 0040db62 - terrain-impact reports are positional
            // one-shots, not flat non-positional playbacks.
            let water = !hell && self.terrain_is_water(x, z);
            self.debug_explosion_site_counts
                .entry("impact-ground")
                .and_modify(|count| *count += 1)
                .or_insert(1);
            self.positional_sound_events.push(PositionalSoundEvent {
                spec: if water { WATER_EXPLOSION_SOUND } else { LAND_EXPLOSION_SOUND },
                x,
                z,
                alt,
                source: None,
            });
            // `004a92c2` calls kill-self 004aa0ba AFTER the land/water
            // explosion spawn - the projectile's flags byte stays nonzero
            // through the effect allocation so the spawned object cannot
            // claim the dying slot. A live occupant here is a reclaim, not
            // the recorded projectile - it must not inherit the byte clear.
            if let Some(projectile) = self.objects.get_mut_index(projectile_index) {
                if !projectile.alive && projectile.has_live_flags_byte() {
                    projectile.retire_kill_self();
                }
            }
        }
    }

    /// Resolve deferred blast damage pulses in their original insertion order.
    /// Victim selection, damage, directional subsystem effects, and master-RNG
    /// consumption intentionally remain at the post-ground-impact ordering
    /// point where these pulses were previously resolved inline.
    pub(in crate::sim) fn resolve_blast_pulses(
        &mut self,
        blast_pulses: Vec<(u32, i64, i64, i64, i64, CollisionProfile, i64)>,
    ) {
        let local_player_index = self.player.map(|id| i64::from(id.index));
        // Blast damage pulses - cylinder test, binary in/out with no falloff
        // and no team filtering (ai-behavior-spec §9.4). The oracle neighbor
        // scan terminates on the first hit and the damage body runs once per
        // pulse: at most one victim per pulse (collision-spec §1.5). Arena
        // order is the reimplementation's scan-order approximation until the
        // x-sorted neighbor cursor is reproduced.
        for (origin_index, explosion_x, explosion_z, explosion_alt, payload, shape, attacker_owner) in blast_pulses {
            let victim = self.objects.iter_indexed().find_map(|(victim_index, victim)| {
                if !victim.alive
                    || victim_index == origin_index
                    || !victim.is_collidable()
                    || victim.behavior.is_ordnance()
                    || victim.behavior == crate::object::Behavior::Effect
                {
                    return None;
                }
                // Oracle blast victim selection - the shared `0044fccd`
                // neighbor-scan narrow phase (collision-spec §1.3) with the
                // explosion as scan subject: strict pseudoabs radius cube on
                // the per-object radii sum, octagonal horizontal cylinder on
                // the type +0x90 radius sum, and the directional one-sided
                // vertical interval test with the low-slot aircraft shortcut.
                // The victim's own radius participates, so blast striking the
                // hull edge of a large ship or building still reaches it; the
                // legacy center-distance circle test silently excluded every
                // victim whose radius exceeded the explosion's.
                let profile = self.collision_profile_at(victim_index, victim);
                let delta_x = i64::from(position_delta32(explosion_x, victim.x));
                let delta_z = i64::from(position_delta32(explosion_z, victim.z));
                let altitude_delta = i64::from(position_delta32(explosion_alt, victim.alt));
                let coarse_radius_sum = profile.coarse_radius + shape.coarse_radius;
                if !(pseudoabs(delta_x) < coarse_radius_sum
                    && pseudoabs(delta_z) < coarse_radius_sum
                    && pseudoabs(altitude_delta) < coarse_radius_sum)
                {
                    return None;
                }
                if octagonal_hdist(delta_x, delta_z)
                    > profile.horizontal_radius + shape.horizontal_radius
                {
                    return None;
                }
                let vertical_hit = if altitude_delta >= 0 {
                    victim_index < 10
                        || altitude_delta + shape.lower_extent <= profile.upper_extent
                } else {
                    altitude_delta + shape.upper_extent >= profile.lower_extent
                };
                vertical_hit.then_some(victim_index)
            });
            if let Some(victim_index) = victim {
                // Lobby modifiers scale the blast payload before any of the
                // directional/damage-body reads below, exactly as the direct
                // hit tail does.
                let payload = self.modified_hull_damage(victim_index, payload);
                let directional_facts = self.objects.get_index(victim_index).and_then(|victim| {
                    (victim.hull > payload
                        && matches!(
                            victim.behavior,
                            crate::object::Behavior::Helicopter | crate::object::Behavior::FixedWing
                        ))
                    .then_some((victim.x, victim.z, victim.alt, victim.yaw))
                });
                // Same 004aaa49 feedback as the direct-hit tail: the
                // positional helper 0040db62 reports AX=0x1102 at the
                // surviving aircraft victim and consumes one master-RNG
                // pitch draw before the routine's own draw.
                let directional_random = directional_facts.map(|(victim_x, victim_z, victim_alt, _)| {
                    self.positional_sound_events.push(PositionalSoundEvent {
                        spec: AIRCRAFT_HIT_FEEDBACK_SOUND,
                        x: victim_x,
                        z: victim_z,
                        alt: victim_alt,
                        source: None,
                    });
                    let _hit_report_pitch =
                        cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                    cg_mission::ai::advance_oracle_rng(&mut self.wind.rng)
                });
                let victim_pre_hull = self
                    .objects
                    .get_index(victim_index)
                    .map(|victim| victim.hull)
                    .unwrap_or(0);
                if let Some(victim) = self.objects.get_mut_index(victim_index) {
                    let pre_hit_hull = victim.hull;
                    // The shared oracle central damage body ignores victims
                    // whose hitpoint cell was already nonpositive; later pulses
                    // neither accumulate damage nor overwrite the fatal owner.
                    if pre_hit_hull > 0 {
                        victim.hull -= payload;
                        victim.damage += payload;
                        if victim.hull <= 0 {
                            self.fatal_damage_sources.insert(
                                object_key(victim_index, victim.generation),
                                attacker_owner,
                            );
                            // Same `DAT_00462c19` local-player attacker latch
                            // as the direct central damage body above.
                            if Some(attacker_owner) == local_player_index {
                                self.music_player_kill_latch = true;
                            }
                        }
                    }
                    if let Some(unit) = victim.unit {
                        if unit.0 < 64 {
                            self.unit_attacked[unit.0 as usize] = 1;
                        }
                    }
                    // hp<=0 is consumed by the destruction state machine
                    // after damage application; wreck slots stay alive.
                    // Surviving aircraft receive directional subsystem
                    // damage exactly like direct projectile hits
                    // (damage-model spec §4.2/§4.3 - the blast pipeline
                    // jumps into the same central damage body).
                    if victim.hull > 0
                        && payload < pre_hit_hull
                        && matches!(
                            victim.behavior,
                            crate::object::Behavior::Helicopter | crate::object::Behavior::FixedWing
                        )
                    {
                        if let (Some((target_x, target_z, _target_alt, target_yaw)), Some(random_bits)) = (directional_facts, directional_random) {
                            let bearing = crate::helicopter_dynamics::oracle_vector_angle(
                                (explosion_x - target_x) as i32,
                                (explosion_z - target_z) as i32,
                            );
                            crate::helicopter_dynamics::apply_directional_hit(
                                &mut victim.dynamics,
                                target_yaw,
                                bearing,
                                payload as i32,
                                random_bits,
                            );
                        }
                    }
                }
                // The oracle damage applicator's victim-countdown reload is
                // inside its hitpoint-positive gate (004aa0ab), so a blast
                // pulse absorbed by an already-dead victim - a collapsing
                // building corpse is the common case - is fully inert and
                // cannot restart the destruction countdown. Without this
                // gate every pulse forced the countdown back to one and the
                // collapse verbs re-emitted their explosion/debris bursts at
                // the pulse cadence.
                if victim_pre_hull > 0 {
                    self.force_damage_countdown(victim_index);
                }
            }
        }
    }
}
