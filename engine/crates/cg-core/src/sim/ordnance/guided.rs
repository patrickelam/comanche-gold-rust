use super::*;
use crate::object::object_flags;
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    oracle_angle_degrees_signed as degrees,
    position_units_for_feet as feet,
};

/// Anti-air payload written at `004a9152` when a Stinger victim carries
/// the Air/Goal bit.
const STINGER_AA_PAYLOAD: i64 = 30;

/// Object-loop implementation for `Behavior::Hellfire`. This is a free
/// function rather than a `Sim` method because the ascending object loop
/// already holds the object-arena borrow; guidance state, launcher links,
/// owner target links, collision data, terrain service, and deferred hit /
/// impact queues are independent split borrows whose scan and insertion
/// ordering are part of the oracle behavior.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn tick_hellfire_object(
    object: &mut crate::object::Object,
    object_index: u32,
    collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    owner_target_links: &std::collections::HashMap<u32, i64>,
    ordnance_payloads: &std::collections::HashMap<u64, crate::vehicle::GroundWeaponDamage>,
    beam_launcher: Option<(BeamLauncherState, bool)>,
    missile_states: &mut std::collections::HashMap<u32, MissileState>,
    launcher_missile_links: &mut std::collections::HashMap<u32, u32>,
    retired_missile_states: &mut std::collections::HashMap<u32, (u32, MissileState)>,
    ordnance_type_profiles: &std::collections::HashMap<u32, CollisionProfile>,
    flight: &Option<FlightServices>,
    projectile_hits: &mut Vec<ProjectileHit>,
    ground_impacts: &mut Vec<GroundImpact>,
    scan_point_ctors: &mut Vec<(u32, ScanPointCtor)>,
) {
    // HELL tick `004a92eb` (guided-weapons-spec §3), also
    // covering the Sidewinder override `004a96f5` through the
    // state's sidewinder flag. Cadence: age increments every
    // tick; ttl/guidance/object scan run on even ages; motor,
    // half gravity, drag, integration and the terrain test
    // run every tick.
    object.age += 1;
    let age = object.age;
    let mut state = missile_states.get(&object_index).copied().unwrap_or(MissileState {
        own_target: -1,
        owner: -1,
        guidance_range: 0,
        half_range: 0,
        loft_bias: 0,
        desired_pitch: 0,
        desired_yaw: object.yaw,
        sidewinder: false,
        beam_rider: false,
    });
    // Mid-flight object collision scan - owner-link protection, coarse
    // radius 0xffffc and refined HELL_H type geometry. Stock HELL keeps the
    // oracle's even-tick cadence; faster beam riders scan every tick so the
    // higher speed does not tunnel through small vehicles.
    let mut scan_midflight = |object: &mut crate::object::Object, state: &MissileState| {
        if object.has_live_flags_byte() {
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, hit_flags)) =
                ordnance_scan_with_type_profiles(
                    collision_snapshot,
                    object_index,
                    state.owner,
                    object.x,
                    object.z,
                    object.alt,
                    MISSILE_RADIUS,
                    HELLFIRE_COLLISION_SHAPE,
                    false,
                    Some(ordnance_type_profiles),
                ) {
                // Pending retire - the flags byte stays set through
                // this object's own scan-point constructor drain;
                // `004aa0ba` clears it at the end of the turn.
                object.alive = false;
                // `004a9503`/`004a98c3`: the five-chunk burst and the
                // type-9 NUKEBOOM constructor run inside this same
                // body at the missile's scan position.
                queue_missile_death_ctors(
                    scan_point_ctors,
                    object_index,
                    object,
                    crate::weapons::EffectKind::NukeBoom,
                    true,
                    state.owner,
                );
                projectile_hits.push((
                    hit_index, hit_x, hit_z, hit_alt,
                    ordnance_hit_payload(
                        ordnance_payloads,
                        object_index,
                        object.generation,
                        object.hull,
                        None,
                        hit_flags,
                    ),
                    object.vx, object.vy, object.vz,
                    crate::object::Behavior::Hellfire, object.x, object.z, object.alt, state.owner,
                    object_index,
                ));
            }
        }
    };
    if age & 1 == 0 {
        // Hard ttl 1500, even ticks only.
        if age > 1_500 {
            object.retire_kill_self();
        } else {
            if state.beam_rider {
                // Manual beam riding has no target source at all. After a
                // short boost/capture phase the round pursues a point on the
                // launcher's current beam; losing the launcher-to-missile
                // terrain line merely freezes the last attitude because the
                // physical beam cannot reach the round.
                if age >= 8 {
                    if let Some((launcher, los_clear)) = beam_launcher {
                        if los_clear {
                            let (desired_pitch, desired_yaw) = beam_guidance_solution(
                                object.x,
                                object.z,
                                object.alt,
                                launcher,
                            );
                            state.desired_pitch = desired_pitch;
                            state.desired_yaw = desired_yaw;
                            // Angle-of-attack feedforward: thrust acts along
                            // the nose but gravity acts on the velocity
                            // vector, so an uncompensated round settles into
                            // an equilibrium flying parallel to the beam one
                            // nose-to-flight-path lag angle below it - at the
                            // fixed look-ahead distance several feet low,
                            // which digs ground-target shots into the dirt
                            // short of the aim point. Commanding the aim
                            // direction plus the current nose-to-flight-path
                            // lag makes the flight path rather than the nose
                            // converge on the beam.
                            let horizontal_speed = octagonal_hdist(object.vx, object.vz);
                            let (flight_path_pitch, _) = elevation32(object.vy, horizontal_speed);
                            let pitch_lag =
                                (object.pitch as i32).wrapping_sub(flight_path_pitch);
                            object.pitch = steer_angle(
                                object.pitch as i32,
                                desired_pitch.wrapping_add(pitch_lag),
                                BEAM_STEER_BAND,
                                BEAM_STEER_SLEW,
                            ) as u32;
                            object.yaw = steer_angle(
                                object.yaw as i32,
                                state.desired_yaw as i32,
                                BEAM_STEER_BAND,
                                BEAM_STEER_SLEW,
                            ) as u32;
                        }
                    }
                }
            } else {
                // Target source: HELL re-reads the LAUNCHER'S
                // current target link every even tick (post-launch
                // retargeting, silent resume on reacquisition);
                // Sidewinder uses its own spawn-inherited copy.
                let target_link = if state.sidewinder {
                    state.own_target
                } else {
                    owner_target_links
                        .get(&(state.owner as u32))
                        .copied()
                        .unwrap_or(state.own_target)
                };
                let target_entry = if target_link >= 0 {
                    collision_snapshot
                        .iter()
                        .find(|&&(row_index, ..)| row_index as i64 == target_link)
                        .copied()
                } else {
                    None
                };
                let target_valid = target_entry
                    .map(|(_, _, _, _, _, row_flags)| row_flags & 224 != 0)
                    .unwrap_or(false);
                if target_valid {
                    let (target_index, target_x, target_z, target_alt, target_behavior, _) =
                        target_entry.unwrap();
                    if age == 8 || age & 15 == 0 {
                        // Guidance solution (§3.2). Position
                        // reference simplification: the oracle's
                        // aircraft designator-memory arrays are
                        // approximated by the target's live
                        // position - equivalent while the
                        // launcher's memory tracks tightly.
                        // PN-family horizontal law, navigation
                        // constant 2. Oracle bytes compute
                        // desired = 2·tb − (vb+180°) through the
                        // missile-from-target bearing; the exact
                        // compass orientation of the oracle's
                        // polar helper is an open inference, so
                        // this is the algebraically equivalent
                        // pursuit form with the heading error
                        // doubled - direct pursuit is a fixed
                        // point and corrections gain ×2.
                        let velocity_bearing = bearing32(object.vx, object.vz);
                        let delta_x = i64::from(position_delta32(object.x, target_x));
                        let delta_z = i64::from(position_delta32(object.z, target_z));
                        let to_target = bearing32(
                            i64::from(position_delta32(target_x, object.x)),
                            i64::from(position_delta32(target_z, object.z)),
                        );
                        let heading_error =
                            to_target.wrapping_sub(velocity_bearing) as i32;
                        state.desired_yaw = (velocity_bearing as i32)
                            .wrapping_add(heading_error.wrapping_mul(2))
                            as u32;
                        let target_centre_offset = ordnance_type_profiles
                            .get(&target_index)
                            .copied()
                            .unwrap_or_else(|| CollisionProfile::fallback(target_behavior))
                            .vertical_center();
                        let altitude_delta = i64::from(position_delta32(
                            target_alt + target_centre_offset,
                            object.alt,
                        ));
                        let horizontal_distance = octagonal_hdist(delta_x, delta_z);
                        let (mut elevation, slant_range) =
                            elevation32(altitude_delta, horizontal_distance);
                        state.guidance_range = slant_range;
                        // Close-range steepening inside ≈26.6 wu.
                        if slant_range < feet(20) {
                            elevation = elevation.wrapping_sub(degrees(10));
                        }
                        if slant_range * 3 / 4 < state.half_range {
                            // Terminal phase - loft bias cancelled
                            // and horizontal velocity zeroed
                            // exactly once.
                            if state.loft_bias != 0 {
                                state.loft_bias = 0;
                                object.vx = 0;
                                object.vz = 0;
                            }
                        } else {
                            // Lofted-climb bias while cruising.
                            elevation = elevation.wrapping_add(state.loft_bias as i32);
                        }
                        state.desired_pitch = elevation;
                    }
                    // Steering application every even tick -
                    // HELL band ±4.0°, saturation ≈3.5°.
                    let current_pitch = object.pitch as i32;
                    let steered_pitch = steer_angle(
                        current_pitch,
                        state.desired_pitch,
                        degrees(4),
                        degree_fraction(7, 2),
                    );
                    object.pitch = steered_pitch as u32;
                    object.yaw = steer_angle(
                        object.yaw as i32,
                        state.desired_yaw as i32,
                        degrees(4),
                        degree_fraction(7, 2),
                    ) as u32;
                }
            }
        }
    }
    if state.beam_rider || age & 1 == 0 {
        scan_midflight(object, &state);
    }
    if object.alive && object.has_live_flags_byte() {
        // Continuous-burn motor (§3.4): T = 0x7800 every
        // tick, half gravity, drag 1/16 per axis per tick.
        let thrust = if state.beam_rider {
            BEAM_RIDER_THRUST
        } else {
            30_720i32
        };
        let horizontal_accel =
            crate::flight::fmul31(thrust, crate::flight::oracle_cos(object.pitch));
        let vertical_accel =
            crate::flight::fmul31(thrust, crate::flight::oracle_sin(object.pitch));
        object.vx -=
            crate::flight::fmul31(horizontal_accel, crate::flight::oracle_sin(object.yaw)) as i64;
        object.vz -=
            crate::flight::fmul31(horizontal_accel, crate::flight::oracle_cos(object.yaw)) as i64;
        object.vy += (-1552i64 >> 1) + vertical_accel as i64;
        object.vx -= object.vx >> 4;
        object.vz -= object.vz >> 4;
        object.vy -= object.vy >> 4;
        // Cosmetic nose-drop after age 1200 - oracle pitch is
        // positive nose-up, so the drop trends toward the
        // negative ≈70° floor.
        if age > 1_200 {
            apply_cosmetic_nose_drop(&mut object.pitch, degrees(3));
        }
        let next_x = wrapped_position_add(object.x, object.vx);
        let next_z = wrapped_position_add(object.z, object.vz);
        let next_alt = wrapped_position_add(object.alt, object.vy);
        let ground_height = flight
            .as_ref()
            .map(|services| (services.terrain_height)(next_x as i32, next_z as i32) as i64);
        if ground_height
            .map(|height| next_alt <= height)
            .unwrap_or(false)
        {
            // Pending retire - the flags byte clears at the end of this
            // object's turn (`004aa0ba`), after its queued constructors
            // have claimed their slots.
            object.alive = false;
            // Terminal object test - the EXPANDED scan
            // variant (r = 3·missile_radius + victim_radius
            // cube): a near-miss terminal dive still counts.
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, hit_flags)) =
                ordnance_scan_with_type_profiles(
                collision_snapshot,
                object_index,
                state.owner,
                object.x,
                object.z,
                object.alt,
                MISSILE_RADIUS,
                HELLFIRE_COLLISION_SHAPE,
                true,
                Some(ordnance_type_profiles),
            ) {
                queue_missile_death_ctors(
                    scan_point_ctors,
                    object_index,
                    object,
                    crate::weapons::EffectKind::NukeBoom,
                    true,
                    state.owner,
                );
                projectile_hits.push((
                    hit_index, hit_x, hit_z, hit_alt,
                    ordnance_hit_payload(
                        ordnance_payloads,
                        object_index,
                        object.generation,
                        object.hull,
                        None,
                        hit_flags,
                    ),
                    object.vx, object.vy, object.vz,
                    crate::object::Behavior::Hellfire, object.x, object.z, object.alt, state.owner,
                    object_index,
                ));
            } else {
                scan_point_ctors.push((object_index, ScanPointCtor::LandExplosion {
                    hell: true,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    owner: state.owner,
                }));
                ground_impacts.push((object.x, object.z, object.alt, crate::object::Behavior::Hellfire, state.owner, object_index));
            }
        } else {
            object.x = next_x;
            object.z = next_z;
            object.alt = next_alt.min(ORACLE_ALTITUDE_CAP);
        }
    }
    if object.alive && object.has_live_flags_byte() {
        missile_states.insert(object_index, state);
    } else {
        missile_states.remove(&object_index);
        // Kill-self does not touch the oracle guidance lanes: the dead
        // slot keeps exporting the last state until a new constructor
        // claims it (generation guard in `retired_missile_state`).
        retired_missile_states.insert(object_index, (object.generation, state));
        if state.owner >= 0
            && launcher_missile_links.get(&(state.owner as u32)).copied() == Some(object_index)
        {
            launcher_missile_links.remove(&(state.owner as u32));
        }
    }
}

/// Object-loop implementation for `Behavior::Stinger`. This is a free
/// function rather than a `Sim` method because the ascending object loop
/// already holds the object-arena borrow; guidance state, launcher links,
/// collision data, terrain service, and deferred hit/impact/smoke queues are
/// independent split borrows whose scan and insertion ordering are part of the
/// oracle behavior.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn tick_stinger_object(
    object: &mut crate::object::Object,
    object_index: u32,
    collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    live_target: Option<(u32, i64, i64, i64, crate::object::Behavior, u32)>,
    live_rows: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    missile_states: &mut std::collections::HashMap<u32, MissileState>,
    launcher_missile_links: &mut std::collections::HashMap<u32, u32>,
    retired_missile_states: &mut std::collections::HashMap<u32, (u32, MissileState)>,
    ordnance_type_profiles: &std::collections::HashMap<u32, CollisionProfile>,
    ordnance_payloads: &std::collections::HashMap<u64, crate::vehicle::GroundWeaponDamage>,
    flight: &Option<FlightServices>,
    projectile_hits: &mut Vec<ProjectileHit>,
    ground_impacts: &mut Vec<GroundImpact>,
    smoke_spawns: &mut Vec<(u32, crate::object::Object)>,
    scan_point_ctors: &mut Vec<(u32, ScanPointCtor)>,
) {
    // STGR tick `004a8f0e` (guided-weapons-spec §4,
    // ai-behavior-spec §9.5d) - fire-and-forget IR missile.
    // Guidance branch every 4th tick; solution recompute on
    // age 8 and 16-tick boundaries; ttl 1020 checked on
    // recompute ticks only. The shared-tail `0044fccd` object
    // scan and the motor/integration tail run every tick.
    object.age += 1;
    let age = object.age;
    let mut state = missile_states.get(&object_index).copied().unwrap_or(MissileState {
        own_target: -1,
        owner: -1,
        guidance_range: 0,
        half_range: 0,
        loft_bias: 0,
        desired_pitch: 0,
        desired_yaw: object.yaw,
        sidewinder: false,
        beam_rider: false,
    });
    if age & 3 == 0 {
        let recompute = age == 8 || age & 15 == 0;
        if recompute && age > 1_020 {
            object.retire_kill_self();
        } else {
            // The missile's OWN spawn-inherited target link -
            // no owner indirection, no reacquisition after
            // permanent lock loss. The oracle body reads the
            // target's lanes live (004a8f0e: `43f2e0[uVar3]` etc.)
            // - a lower-slot target has already ticked this pass -
            // so the live row supersedes the pre-pass snapshot.
            let target_link = state.own_target;
            let target_entry = if target_link >= 0 {
                live_target.or_else(|| {
                    collision_snapshot
                        .iter()
                        .find(|&&(row_index, ..)| row_index as i64 == target_link)
                        .copied()
                })
            } else {
                None
            };
            if let Some((target_index, target_x, target_z, target_alt, target_behavior, target_flags)) =
                target_entry
            {
                if recompute && target_flags & object_flags::SCAN_IDENTITY == 0 {
                    // Target destroyed/untargetable - lock
                    // permanently broken.
                    state.own_target = -1;
                } else {
                    // Altitude-band vertical damping (§4.4),
                    // every guidance tick before the solution.
                    let target_centre_offset = ordnance_type_profiles
                        .get(&target_index)
                        .copied()
                        .unwrap_or_else(|| CollisionProfile::fallback(target_behavior))
                        .vertical_center();
                    let altitude_delta =
                        i64::from(position_delta32(target_alt + target_centre_offset, object.alt));
                    if altitude_delta.abs() <= feet(4) {
                        // Aircraft-launched (owner slot < 10)
                        // or already level/below: halve
                        // vertical velocity.
                        if state.owner < 10 || altitude_delta <= 0 {
                            object.vy -= object.vy >> 1;
                        } else {
                            object.vy -= object.vy >> 4;
                        }
                    }
                    if recompute {
                        // PN-family horizontal law,
                        // navigation constant 3 - the same
                        // pursuit form as HELL with the
                        // heading error tripled.
                        let velocity_bearing = bearing32(object.vx, object.vz);
                        let delta_x = i64::from(position_delta32(object.x, target_x));
                        let delta_z = i64::from(position_delta32(object.z, target_z));
                        let to_target = bearing32(
                            i64::from(position_delta32(target_x, object.x)),
                            i64::from(position_delta32(target_z, object.z)),
                        );
                        let heading_error = to_target.wrapping_sub(velocity_bearing) as i32;
                        state.desired_yaw = (velocity_bearing as i32)
                            .wrapping_add(heading_error.wrapping_mul(3))
                            as u32;
                        // Vertical channel: pure elevated
                        // pursuit at the target centre height.
                        let altitude_delta = i64::from(
                            position_delta32(target_alt + target_centre_offset, object.alt),
                        );
                        let horizontal_distance = octagonal_hdist(delta_x, delta_z);
                        let (elevation, _slant_range) = elevation32(altitude_delta, horizontal_distance);
                        state.desired_pitch = elevation;
                    }
                    // Steering application - band/rate ±3.0°,
                    // with the ±150° gimbal lock-break test
                    // applied to the pre-clamp error in
                    // either channel.
                    let current_pitch = object.pitch as i32;
                    let pitch_error = current_pitch.wrapping_sub(state.desired_pitch);
                    let yaw_error = (object.yaw as i32).wrapping_sub(state.desired_yaw as i32);
                    if pitch_error.abs() > degrees(150) || yaw_error.abs() > degrees(150) {
                        state.own_target = -1;
                    } else {
                        let steered_pitch = steer_angle(
                            current_pitch,
                            state.desired_pitch,
                            degrees(3),
                            degrees(3),
                        );
                        object.pitch = steered_pitch as u32;
                        object.yaw = steer_angle(
                            object.yaw as i32,
                            state.desired_yaw as i32,
                            degrees(3),
                            degrees(3),
                        ) as u32;
                    }
                }
            }
        }
        // Oracle smoke-trail chain (ordnance-effects-spec §stinger trail):
        // trail-puff constructor 004a87d8 runs INSIDE the 4th-tick guidance
        // block at 004a90e7 - after the steering application but before the
        // mid-flight scan (0044fccd) and the every-tick burn/integration
        // tail. The puff therefore carries the missile's PRE-integration
        // position (last record's), post-steering attitude, and the
        // PRE-burn velocity lanes times four (trail-vector encoding - BOOM
        // never integrates it; the GLUE primitive chains the ribbon tail
        // to the rocket's position 4 ticks earlier). Emission is sustained:
        // ages 12..=720 on the 4-tick cadence, target lock or not - the
        // `004a90cd` no-target path lands on the same emit gate.
        if crate::weapons::smoke_windows::stinger_emits(age) {
            smoke_spawns.push((object_index, crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Effect,
                unit: None,
                x: object.x,
                z: object.z,
                alt: object.alt,
                flags: crate::weapons::EffectKind::SmokeTrail.to_object_flags(),
                damage: 0,
                hull: crate::weapons::EffectKind::SmokeTrail.hit_points(),
                age: 0,
                vx: object.vx * crate::weapons::TRAIL_VELOCITY_SCALE,
                vz: object.vz * crate::weapons::TRAIL_VELOCITY_SCALE,
                vy: object.vy * crate::weapons::TRAIL_VELOCITY_SCALE,
                pitch: object.pitch,
                yaw: object.yaw,
                roll: object.roll,
                rotor: 0,
                blast_radius: 0,
                dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
            }));
        }
        // Mid-flight object collision scan `0044fccd` at
        // `004a90ec` - reached ONLY inside this quarter block:
        // the body's top gate `(age & 3) != 0 → jne 0x4a916e`
        // jumps past it entirely, so the scan cadence is every
        // fourth tick, not every tick. It reads the victim
        // lanes LIVE - a lower-slot victim has already moved
        // this pass - with owner-link protection. A detected
        // hit does not zero the missile's flags byte here: the
        // oracle runs the debris burst and typed-effect spawn
        // while the slot stays occupied, then `004aa0ba` at
        // the head of `004aa0fd` writes
        // `byte [edi+0x4452e0],0`. `alive = false` marks the
        // pending retire; the deferred hit drain performs the
        // byte clear at that same byte position.
        if object.alive {
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, victim_flags)) =
                ordnance_scan_with_type_profiles(
                live_rows,
                object_index,
                state.owner,
                object.x,
                object.z,
                object.alt,
                MISSILE_RADIUS,
                STINGER_COLLISION_SHAPE,
                false,
                Some(ordnance_type_profiles),
            ) {
                object.alive = false;
                // `004a90fd`/`004a9163`: the five-chunk burst and the
                // type-0xb AIRBOOM constructor run inside this same body
                // while the missile's flags byte is still nonzero - the
                // scan-point drain claims their table slots before any
                // higher-slot retirement later in this pass can free them.
                queue_missile_death_ctors(
                    scan_point_ctors,
                    object_index,
                    object,
                    crate::weapons::EffectKind::AirBoom,
                    false,
                    state.owner,
                );
                // Anti-air warhead: when the victim carries the
                // Air/Goal bit 0x10, `004a9152` overwrites the
                // projectile's own hit-points lane with 30 and
                // `004aa0fd` reads that lane back as the payload.
                let stock_payload = object.hull;
                if victim_flags & object_flags::AIRBORNE != 0 {
                    object.hull = STINGER_AA_PAYLOAD;
                }
                let payload = ordnance_hit_payload(
                    ordnance_payloads,
                    object_index,
                    object.generation,
                    stock_payload,
                    Some(STINGER_AA_PAYLOAD),
                    victim_flags,
                );
                projectile_hits.push((
                    hit_index, hit_x, hit_z, hit_alt, payload, object.vx, object.vy, object.vz,
                    crate::object::Behavior::Stinger, object.x, object.z, object.alt, state.owner, object_index,
                ));
            }
        }
    }
    if object.alive {
        // Cosmetic nose-drop after age 480 - the oracle writes the
        // pitch lane before the burn trig reads it, so the drop feeds
        // the same tick's thrust direction (004a8f0e:110-116).
        if age > 480 {
            apply_cosmetic_nose_drop(&mut object.pitch, degrees(2));
        }
        // Continuous-burn motor (§4.5): T = 0x3c00, NO
        // gravity, vertical thrust component amplified 8x;
        // drag 1/32 horizontal, 1/8 vertical. The horizontal
        // accumulator 004a7dc4 stays NEGATIVE into the yaw multiply -
        // hi32 of the signed product floors toward -inf, one ulp more
        // negative than negating a positive hi32 on non-multiple
        // products (004a8f0e:115-133).
        let thrust = 15_360i32;
        let horizontal_accel = crate::flight::fmul31(thrust, crate::flight::oracle_cos(object.pitch))
            .wrapping_neg();
        let vertical_accel =
            crate::flight::fmul31(thrust, crate::flight::oracle_sin(object.pitch));
        object.vx +=
            crate::flight::fmul31(horizontal_accel, crate::flight::oracle_sin(object.yaw)) as i64;
        object.vz +=
            crate::flight::fmul31(horizontal_accel, crate::flight::oracle_cos(object.yaw)) as i64;
        object.vy += (vertical_accel as i64) * 8;
        object.vx -= object.vx >> 5;
        object.vz -= object.vz >> 5;
        object.vy -= object.vy >> 3;
        let next_x = wrapped_position_add(object.x, object.vx);
        let next_z = wrapped_position_add(object.z, object.vz);
        let next_alt = wrapped_position_add(object.alt, object.vy);
        let ground_height = flight
            .as_ref()
            .map(|services| (services.terrain_height)(next_x as i32, next_z as i32) as i64);
        if ground_height
            .map(|height| next_alt <= height)
            .unwrap_or(false)
        {
            // Terminal object test - `004a92b2` re-runs the live
            // `0044fccd` neighbor scan on ground contact; a hit
            // branches back into the same `004a90fc` burst path
            // (`jb 0x4a90fc`), otherwise `004a863a` builds the
            // land/water explosion and `004aa0ba` frees the
            // projectile. Either way the byte clear is deferred
            // to the resolution below.
            object.alive = false;
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, victim_flags)) =
                ordnance_scan_with_type_profiles(
                live_rows,
                object_index,
                state.owner,
                object.x,
                object.z,
                object.alt,
                MISSILE_RADIUS,
                STINGER_COLLISION_SHAPE,
                false,
                Some(ordnance_type_profiles),
            ) {
                // Same `004a9152` lane write on the terminal-scan
                // branch - it jumps back into the `004a90fc` path.
                let stock_payload = object.hull;
                if victim_flags & object_flags::AIRBORNE != 0 {
                    object.hull = STINGER_AA_PAYLOAD;
                }
                let payload = ordnance_hit_payload(
                    ordnance_payloads,
                    object_index,
                    object.generation,
                    stock_payload,
                    Some(STINGER_AA_PAYLOAD),
                    victim_flags,
                );
                queue_missile_death_ctors(
                    scan_point_ctors,
                    object_index,
                    object,
                    crate::weapons::EffectKind::AirBoom,
                    false,
                    state.owner,
                );
                projectile_hits.push((
                    hit_index, hit_x, hit_z, hit_alt, payload, object.vx, object.vy, object.vz,
                    crate::object::Behavior::Stinger, object.x, object.z, object.alt, state.owner, object_index,
                ));
            } else {
                // Terminal miss: `004a863a` builds the land/water explosion
                // inside the body before `004aa0ba` frees the projectile.
                scan_point_ctors.push((object_index, ScanPointCtor::LandExplosion {
                    hell: false,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    owner: state.owner,
                }));
                ground_impacts.push((object.x, object.z, object.alt, crate::object::Behavior::Stinger, state.owner, object_index));
            }
        } else {
            object.x = next_x;
            object.z = next_z;
            object.alt = next_alt.min(ORACLE_ALTITUDE_CAP);
        }
    }
    if object.alive {
        missile_states.insert(object_index, state);
    } else {
        missile_states.remove(&object_index);
        // Kill-self does not touch the oracle guidance lanes: the dead
        // slot keeps exporting the last state until a new constructor
        // claims it (generation guard in `retired_missile_state`).
        retired_missile_states.insert(object_index, (object.generation, state));
        if state.owner >= 0
            && launcher_missile_links.get(&(state.owner as u32)).copied() == Some(object_index)
        {
            launcher_missile_links.remove(&(state.owner as u32));
        }
    }
}

/// Queue the death-path constructors an ordnance object hit runs inside
/// the dying projectile's ascending-scan turn: the five-chunk debris burst
/// first (`mov [42e1f0],5` then five `004386d1` calls), then the typed
/// effect (`004a86dc` at `004a9163`/`004a9xxx`). `damaging` selects the
/// blast-tick install (HELL/Sidewinder NUKEBOOM); `owner` is the attacker
/// slot for the parallel owner-link lane.
fn queue_missile_death_ctors(
    scan_point_ctors: &mut Vec<(u32, ScanPointCtor)>,
    object_index: u32,
    object: &crate::object::Object,
    effect_kind: crate::weapons::EffectKind,
    damaging: bool,
    owner: i64,
) {
    scan_point_ctors.push((object_index, ScanPointCtor::DebrisBurst {
        x: object.x,
        z: object.z,
        alt: object.alt,
        vx: object.vx,
        vy: object.vy,
        vz: object.vz,
        parent: object_index,
    }));
    scan_point_ctors.push((object_index, ScanPointCtor::TypedEffect {
        kind: effect_kind,
        x: object.x,
        z: object.z,
        alt: object.alt,
        damaging,
        owner,
    }));
}
