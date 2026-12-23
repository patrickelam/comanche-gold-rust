use super::*;
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    oracle_angle_degrees_signed as degrees,
};

/// Byte-decoded rocket fire-control launch-offset channel (LAB_004ab393):
/// ±30° command clamp, ±1° proportional chase band, and ±0.7°/tick fixed
/// slew. The channel is a positional elevation offset consumed once by the
/// ROCK constructor, not an in-flight guidance input. It shares the oracle
/// positive-nose-up object-angle convention; the symmetric clamp is unchanged
/// by the sign mirror.
pub(in crate::sim) const ROCKET_PITCH_LIMIT: i32 = degrees(30);
pub(in crate::sim) const ROCKET_PITCH_BAND: i32 = degrees(1);
pub(in crate::sim) const ROCKET_PITCH_SLEW: i32 = degree_fraction(7, 10);
/// Enhanced-rocket (`Sim::enhanced_rockets`) horizontal launch-offset
/// channel - a host enhancement with no oracle counterpart. The command
/// clamp reuses the stock pitch channel's ±30° bound so left/right launch
/// aim is symmetric with the existing up/down aim, and the servo slew is
/// ~1.3x the stock pitch rate so the two-axis solution settles promptly.
/// Both rocket aim servos (pitch and yaw) use the faster slew while the
/// option is enabled; disabled, every constant above is used unchanged.
pub(in crate::sim) const ROCKET_YAW_LIMIT: i32 = ROCKET_PITCH_LIMIT;
pub(in crate::sim) const ENHANCED_ROCKET_SLEW: i32 = ROCKET_PITCH_SLEW * 13 / 10;
/// Enhanced-rocket launch loft bias - a fixed ~2° nose-up pitch added to
/// the bare fire-gate attitude at spawn (half the guided-missile spawn
/// bias) so the rocket arcs up out of the launch envelope before the
/// tracker settles it onto the lock. Enhanced-only; stock rockets keep
/// the oracle offset channel.
pub(in crate::sim) const ENHANCED_ROCKET_LAUNCH_PITCH_BIAS: i32 = degrees(2);
/// Enhanced-rocket in-flight tracking (`Sim::rocket_guidance`) - a host
/// enhancement with no oracle counterpart. Pure pursuit of the launch-lock
/// identity with a bounded per-tick slew of ~0.83° on each axis, applied
/// every tick - just above the Stinger guidance law's ~0.75°/tick average.
/// Rockets launch on the nose attitude plus the small loft bias (the
/// fire-control aim offsets are not consumed at spawn), so the tracker
/// owns nearly the whole correction; the faster slew keeps it
/// authoritative without becoming a proxy missile. Thrust, gravity, drag,
/// collision, damage, and lifetime are untouched.
pub(in crate::sim) const ROCKET_GUIDANCE_SLEW: i32 = 9_882_715;
/// Proportional band for the tracking servo - equal to the slew so the
/// halving correction inside the band never exceeds the saturated rate.
pub(in crate::sim) const ROCKET_GUIDANCE_BAND: i32 = ROCKET_GUIDANCE_SLEW;

/// Object-loop implementation for `Behavior::Projectile`. This is a free
/// function rather than a `Sim` method because the ascending object loop
/// already holds the object-arena borrow; the collision snapshot, owner links,
/// type profiles, terrain service, and deferred hit/impact/smoke queues are
/// independent split borrows whose scan and insertion ordering are part of the
/// oracle behavior.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn tick_projectile_object(
    object: &mut crate::object::Object,
    object_index: u32,
    collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ordnance_owners: &std::collections::HashMap<u64, u32>,
    ordnance_type_profiles: &std::collections::HashMap<u32, CollisionProfile>,
    flight: &Option<FlightServices>,
    rocket_live_target: Option<(u32, i64, i64, i64, crate::object::Behavior, u32)>,
    projectile_hits: &mut Vec<ProjectileHit>,
    ground_impacts: &mut Vec<GroundImpact>,
    smoke_spawns: &mut Vec<(u32, crate::object::Object)>,
    scan_point_ctors: &mut Vec<(u32, ScanPointCtor)>,
) {
    // ROCK rocket ballistics - oracle tick 004a9ab5,
    // byte-verified in spec §9.5c. Cadence: object-collision
    // scan, thrust, gravity and drag run only on ages with
    // (age & 3) == 0; position integration and the terrain
    // test run every tick.
    object.age += 1;
    let age = object.age;
    // Enhanced-rocket launch lock: weak in-flight pursuit of the exact
    // object captured at launch. The caller resolves the rocket's
    // (index, generation) guidance entry against the live arena each tick;
    // `None` - no lock, dead target, reused slot, or untargetable occupant -
    // leaves the rocket ballistic with no reacquisition. The bounded slew
    // is deliberately far below the guided-missile laws; thrust, gravity,
    // drag, collision, damage, and lifetime are untouched.
    if object.has_live_flags_byte() {
        if let Some((target_index, target_x, target_z, target_alt, target_behavior, _)) =
            rocket_live_target
        {
            // The tracker is itself the enhancement, so it aims at the
            // raised 75%-height point rather than the oracle centre -
            // matching the launch-offset channel's raised solution and
            // keeping the rocket off the deck on shallow shots.
            let target_profile = ordnance_type_profiles
                .get(&target_index)
                .copied()
                .unwrap_or_else(|| CollisionProfile::fallback(target_behavior));
            let target_centre_offset = target_profile.vertical_aim_upper();
            let delta_x = i64::from(position_delta32(target_x, object.x));
            let delta_z = i64::from(position_delta32(target_z, object.z));
            let desired_yaw = bearing32(delta_x, delta_z);
            let altitude_delta = i64::from(position_delta32(target_alt + target_centre_offset, object.alt));
            let horizontal_distance = octagonal_hdist(delta_x, delta_z);
            let (desired_pitch, _) = elevation32(altitude_delta, horizontal_distance);
            object.yaw = steer_angle(
                object.yaw as i32,
                desired_yaw as i32,
                ROCKET_GUIDANCE_BAND,
                ROCKET_GUIDANCE_SLEW,
            ) as u32;
            object.pitch = steer_angle(
                object.pitch as i32,
                desired_pitch,
                ROCKET_GUIDANCE_BAND,
                ROCKET_GUIDANCE_SLEW,
            ) as u32;
        }
    }
    if age & 3 == 0 {
        // Hard ttl - checked only on integration ticks in the
        // oracle, so effective death ages are 901..=904.
        if age > 900 {
            object.retire_kill_self();
        } else {
            // Object collision scan - endpoint only, no
            // mid-step sampling; the oracle has no proximity
            // fuze. Narrow phase is the radius-cube prefilter
            // ∩ upright octagonal cylinder of collision-spec
            // §1.3: coarse radius 0xaaaa8, refined ROCK_H
            // type geometry. The owner-link
            // slot supplies the oracle's launcher protection.
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, _hit_flags)) =
                ordnance_scan_with_type_profiles(
                    collision_snapshot,
                    object_index,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object.x,
                    object.z,
                    object.alt,
                    PROJECTILE_RADIUS,
                    ROCKET_COLLISION_SHAPE,
                    false,
                    Some(ordnance_type_profiles),
                ) {
                // Pending retire: the flags byte stays set through this
                // object's own scan-point constructor drain - `004aa0ba`
                // clears it at the end of the turn.
                object.alive = false;
                // The type-0xb AIRBOOM constructor runs inside this same
                // body - queue it for the scan-point drain.
                scan_point_ctors.push((object_index, ScanPointCtor::TypedEffect {
                    kind: crate::weapons::EffectKind::AirBoom,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    damaging: false,
                    owner: ordnance_owner_link(ordnance_owners, object_index, object.generation),
                }));
                projectile_hits.push((
                    hit_index,
                    hit_x,
                    hit_z,
                    hit_alt,
                    object.hull,
                    object.vx,
                    object.vy,
                    object.vz,
                    crate::object::Behavior::Projectile,
                    object.x,
                    object.z,
                    object.alt,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object_index,
                ));
                // The oracle hit arm jumps to `004aa0fd` - the rest of the
                // projectile verb (motor, gravity, integration, trail
                // emission) does not run on the impact tick.
                return;
            }
        }
    }
    if object.has_live_flags_byte() && age & 3 == 0 {
        // Motor + gravity + drag. Thrust 0xc000 per
        // application while age <= 120, attitude-directed
        // through the amplitude-2^31 sine table (fmul31
        // computes a·sin(θ) exactly in a's own units).
        // Thrust accelerates along physical forward
        // `(-sin yaw, -cos yaw)`: horizontal magnitude is
        // subtracted in the oracle positive-longitudinal
        // basis. Vertical thrust uses the byte stream's
        // `+sin(pitch)` directly because object pitch is the
        // oracle positive-nose-up angle.
        let mut vertical_accel = 0i32;
        if age <= 120 {
            let thrust = 49152i32;
            let horizontal_accel =
                crate::flight::fmul31(thrust, crate::flight::oracle_cos(object.pitch));
            vertical_accel =
                crate::flight::fmul31(thrust, crate::flight::oracle_sin(object.pitch));
            object.vx -=
                crate::flight::fmul31(horizontal_accel, crate::flight::oracle_sin(object.yaw))
                    as i64;
            object.vz -=
                crate::flight::fmul31(horizontal_accel, crate::flight::oracle_cos(object.yaw))
                    as i64;
        }
        // Gravity: zero through burn (ages 1..120) and coast
        // (121..239); from age 240 the oracle applies
        // -1552*8 = -12416 per integration tick. The burn
        // window never overlaps 240, so the age test alone
        // reproduces the oracle's eax suppression.
        let gravity_step: i64 = if age >= 240 { -12416 } else { 0 };
        object.vy += gravity_step + vertical_accel as i64;
        // Drag on all three axes, arithmetic shift.
        object.vx -= object.vx >> 7;
        object.vz -= object.vz >> 7;
        object.vy -= object.vy >> 7;
        // Cosmetic nose-drop: only when age > 300 the oracle
        // applies `pitch −= 0xb60b60` if pitch is above
        // −0x31c71c40 in its positive-up convention. The
        // subtract is unconditional once the test passes (it
        // may cross the floor; there is no clamp).
        if age > 300 {
            apply_cosmetic_nose_drop(&mut object.pitch, cg_mission::oracle_angle_degrees(1) as i32);
        }
    }
    if object.has_live_flags_byte() {
        // Every tick: pos += vel, then the terrain test.
        // Positions store only while airborne - on the impact
        // tick the pre-impact position stands, matching the
        // oracle's control flow.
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
            // Pending retire - `004a92c2` keeps the flags byte set through
            // the explosion/effect allocation; `004aa0ba` clears it at the
            // end of this object's turn.
            object.alive = false;
            // Terminal object rescan (collision-spec §2.1):
            // on terrain contact ROCK repeats `0044fccd` at
            // the old stored position - a rocket striking
            // the ground at the victim's feet registers as
            // an object hit, not a terrain impact.
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, _hit_flags)) =
                ordnance_scan_with_type_profiles(
                    collision_snapshot,
                    object_index,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object.x,
                    object.z,
                    object.alt,
                    PROJECTILE_RADIUS,
                    ROCKET_COLLISION_SHAPE,
                    false,
                    Some(ordnance_type_profiles),
                ) {
                scan_point_ctors.push((object_index, ScanPointCtor::TypedEffect {
                    kind: crate::weapons::EffectKind::AirBoom,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    damaging: false,
                    owner: ordnance_owner_link(ordnance_owners, object_index, object.generation),
                }));
                projectile_hits.push((
                    hit_index,
                    hit_x,
                    hit_z,
                    hit_alt,
                    object.hull,
                    object.vx,
                    object.vy,
                    object.vz,
                    crate::object::Behavior::Projectile,
                    object.x,
                    object.z,
                    object.alt,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object_index,
                ));
            } else {
                scan_point_ctors.push((object_index, ScanPointCtor::LandExplosion {
                    hell: false,
                    x: object.x,
                    z: object.z,
                    alt: object.alt,
                    owner: ordnance_owner_link(ordnance_owners, object_index, object.generation),
                }));
                ground_impacts.push((
                    object.x,
                    object.z,
                    object.alt,
                    crate::object::Behavior::Projectile,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object_index,
                ));
            }
            return;
        } else {
            object.x = next_x;
            object.z = next_z;
            // Oracle hard altitude cap 0x7ffffff.
            object.alt = next_alt.min(ORACLE_ALTITUDE_CAP);
        }
    }
    // Oracle rocket smoke-trail chain (ordnance-effects-spec
    // §rocket smoke-trail): during the burn window the ROCK
    // tick spawns a TRAIL object on its 4th-tick cadence.
    // The trail object is STATIONARY - BOOM does not
    // integrate position; its velocity field is a pure
    // trail-vector encoding (rocket velocity ×4) that the
    // GLUE primitive uses to chain the ribbon tail to the
    // rocket's position 4 ticks earlier. Adjacent segments
    // therefore join into one continuous stationary ribbon,
    // each segment following the zero-countdown recurrence
    // death tick 1 + 4*(8-1) = 29.
    if object.has_live_flags_byte() && crate::weapons::smoke_windows::rocket_emits(age) {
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
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        }));
    }
}
