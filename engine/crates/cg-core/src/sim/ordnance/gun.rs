use super::*;
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    oracle_angle_degrees_signed as degrees,
    position_units_for_feet as feet,
};

/// Cannon constants anchored to the ordnance decode. TRACER/BULL payload is
/// 3 and BULL gravity is `(global_gravity * 3) >> 3` with the global gravity
/// -1552, exactly -582 per tick. The oracle's muzzle impulse magnitude is
/// 0xd5552 - ten feet per tick (600 ft/s at 60 Hz). The byte stream's
/// negative longitudinal sign is physical forward in the oracle frame.
pub(in crate::sim) const BULLET_PAYLOAD: i64 = 3;
pub(in crate::sim) const BULLET_GRAVITY: i64 = (-1552 * 3) >> 3;
pub(in crate::sim) const BULLET_IMPULSE: i32 = feet(10) as i32;
/// Cannon fire-control byte constants in the oracle positive-nose-up
/// elevation convention. The azimuth/elevation training limits themselves
/// (±60°, -50°/+22°) now live in `VehicleProfile::COMANCHE`, which carries
/// the oracle values verbatim. The servo band and per-tick slew rates are
/// unaffected by angle orientation.
pub(in crate::sim) const GUN_SERVO_BAND: i32 = degrees(2);
pub(in crate::sim) const GUN_ELEVATION_SLEW: i32 = degree_fraction(7, 5);
pub(in crate::sim) const GUN_AZIMUTH_SLEW: i32 = degree_fraction(7, 10);
/// Finest aim-height granularity the advanced-cannon terrain search
/// resolves: one foot in object units.
const CANNON_AIM_SEARCH_PRECISION: i64 = feet(1);
/// BULL rounds integrate for 301 ticks before the even-age ttl check
/// retires them; the aim probe uses the same window.
const CANNON_AIM_PROBE_TICKS: usize = 301;

/// Discrete direct-fire gravity drop over level ground in oracle position
/// units. `horizontal_distance` and `muzzle_velocity` use the same object
/// units as the projectile integrator. This is the positive magnitude of the
/// fire-control ballistic compensation: the exact `(t²+t)/2` accumulation of
/// the per-tick gravity lane, not a continuous-ballistics approximation.
pub fn direct_fire_ballistic_drop(horizontal_distance: i64, muzzle_velocity: i32) -> i64 {
    if horizontal_distance <= 0 || muzzle_velocity <= 0 {
        return 0;
    }
    let flight_ticks = horizontal_distance / i64::from(muzzle_velocity);
    ((flight_ticks * flight_ticks + flight_ticks) * ORACLE_GRAVITY * -3) >> 4
}

/// Oracle positional servo chase shared by the cannon azimuth/elevation
/// channels: inside the proportional band the position closes half the
/// remaining error per tick; outside it the channel slews at the channel's
/// fixed rate. The input/output are signed angle units, not angular rates.
pub(in crate::sim) fn chase_gun_servo(current: i32, desired: i32, band: i32, slew: i32) -> i32 {
    let diff = current.wrapping_sub(desired);
    if diff < 0 {
        if diff > -band {
            current.wrapping_sub(diff >> 1)
        } else {
            current.wrapping_add(slew)
        }
    } else if diff < band {
        current.wrapping_sub(diff >> 1)
    } else {
        current.wrapping_sub(slew)
    }
}

/// Advance the player cannon/rocket positional fire-control servos by one
/// simulation tick. The target solution itself is authority state; this is
/// only the oracle's every-tick positional chase of already-commanded lanes
/// (LAB_004ab393), shared with client-side ownship prediction so weapon
/// presentation does not step only at world-update cadence.
pub fn chase_player_weapon_servos(
    dynamics: &mut crate::helicopter_dynamics::HelicopterDynamics,
    enhanced_rockets: bool,
) {
    dynamics.gun_elevation = chase_gun_servo(
        dynamics.gun_elevation,
        dynamics.desired_gun_elevation,
        GUN_SERVO_BAND,
        GUN_ELEVATION_SLEW,
    );
    dynamics.gun_azimuth = chase_gun_servo(
        dynamics.gun_azimuth,
        dynamics.desired_gun_azimuth,
        GUN_SERVO_BAND,
        GUN_AZIMUTH_SLEW,
    );
    // Mount one uses the same positional-servo byte model as the oracle's
    // primary cannon. On single-cannon aircraft both lanes stay zero, so
    // these extra chases cannot alter stock state.
    dynamics.secondary_gun_elevation = chase_gun_servo(
        dynamics.secondary_gun_elevation,
        dynamics.desired_secondary_gun_elevation,
        GUN_SERVO_BAND,
        GUN_ELEVATION_SLEW,
    );
    dynamics.secondary_gun_azimuth = chase_gun_servo(
        dynamics.secondary_gun_azimuth,
        dynamics.desired_secondary_gun_azimuth,
        GUN_SERVO_BAND,
        GUN_AZIMUTH_SLEW,
    );
    // Enhanced rockets slew both aim servos ~30% faster than the stock
    // pitch-aim rate; the stock path keeps ROCKET_PITCH_SLEW.
    let rocket_slew = if enhanced_rockets {
        ENHANCED_ROCKET_SLEW
    } else {
        ROCKET_PITCH_SLEW
    };
    dynamics.rocket_pitch_offset = chase_gun_servo(
        dynamics.rocket_pitch_offset,
        dynamics.desired_rocket_pitch_offset,
        ROCKET_PITCH_BAND,
        rocket_slew,
    );
    dynamics.rocket_yaw_offset = chase_gun_servo(
        dynamics.rocket_yaw_offset,
        dynamics.desired_rocket_yaw_offset,
        ROCKET_PITCH_BAND,
        rocket_slew,
    );
    dynamics.beam_pitch_offset = chase_gun_servo(
        dynamics.beam_pitch_offset,
        dynamics.desired_beam_pitch_offset,
        BEAM_SERVO_BAND,
        BEAM_SERVO_SLEW,
    );
    dynamics.beam_yaw_offset = chase_gun_servo(
        dynamics.beam_yaw_offset,
        dynamics.desired_beam_yaw_offset,
        BEAM_SERVO_BAND,
        BEAM_SERVO_SLEW,
    );
}

/// Type-8 bullet-impact effect constructor `004a8693`. Unlike the generic
/// `004a86dc` effect entry, this oracle entry selects the DIRTHIT template
/// and jumps straight to object allocation: it does not invoke the positional
/// sound helper and therefore consumes no master-RNG pitch draw. The caller
/// constructs this object before retiring the source bullet.
pub(in crate::sim) fn bullet_impact_effect_object(x: i64, z: i64, alt: i64) -> crate::object::Object {
    crate::object::Object {
        generation: 0,
        alive: true,
        behavior: crate::object::Behavior::Effect,
        unit: None,
        x,
        z,
        alt,
        flags: crate::weapons::EffectKind::DirtHit.to_object_flags() | 1,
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
    }
}

/// Object-loop implementation for `Behavior::Bullet`. This is a free function
/// rather than a `Sim` method because the ascending object loop holds the
/// current object borrow; the collision snapshot, owner links, type profiles,
/// terrain service, deferred damage queue, and impact-effect output are
/// independent split borrows whose scan and insertion ordering are part of
/// the oracle behavior.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn tick_bullet_object(
    object: &mut crate::object::Object,
    object_index: u32,
    collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ordnance_owners: &std::collections::HashMap<u64, u32>,
    ordnance_payloads: &std::collections::HashMap<u64, crate::vehicle::GroundWeaponDamage>,
    ordnance_type_profiles: &std::collections::HashMap<u32, CollisionProfile>,
    flight: &Option<FlightServices>,
    projectile_hits: &mut Vec<ProjectileHit>,
    impact_effect: &mut Option<(i64, i64, i64)>,
) {
    // BULL bullet/tracer ballistics - oracle tick 004a8d19.
    // Age increments every tick; ttl and object collision scan
    // run only on even ages. Gravity is `(global * 3) >> 3`
    // every tick; there is no drag and no motor thrust.
    object.age += 1;
    let age = object.age;
    if age & 1 == 0 {
        // Hard ttl 300, checked only on even ages, so the
        // effective death age is 302.
        if age > 300 {
            object.retire_kill_self();
        } else {
            // Endpoint-only object collision scan - the
            // radius-cube prefilter ∩ octagonal cylinder of
            // collision-spec §1.3. Coarse radius 0xaaaa8;
            // refined BULLET type extents. The owner-link slot
            // protects the launcher object exactly like the
            // oracle scan's owner exclusion.
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, hit_flags)) =
                ordnance_scan_with_type_profiles(
                    collision_snapshot,
                    object_index,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object.x,
                    object.z,
                    object.alt,
                    PROJECTILE_RADIUS,
                    BULLET_COLLISION_SHAPE,
                    false,
                    Some(ordnance_type_profiles),
                ) {
                // Oracle object-impact path `004a8d49`: construct the
                // type-8 effect first, then jump to `004aa0fd` (retire self
                // and apply direct damage). The caller performs construction
                // and retirement at that ordering point; only damage remains
                // in the deferred queue.
                *impact_effect = Some((object.x, object.z, object.alt));
                projectile_hits.push((
                    hit_index,
                    hit_x,
                    hit_z,
                    hit_alt,
                    ordnance_hit_payload(
                        ordnance_payloads,
                        object_index,
                        object.generation,
                        object.hull,
                        None,
                        hit_flags,
                    ),
                    object.vx,
                    object.vy,
                    object.vz,
                    crate::object::Behavior::Bullet,
                    object.x,
                    object.z,
                    object.alt,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object_index,
                ));
                return;
            }
        }
    }
    if object.has_live_flags_byte() {
        // Oracle ordering integrates the tracer position with the
        // pre-gravity velocity and applies the −582/tick drop afterward:
        // oracle impact altitudes sit exactly +582 per flight tick above
        // the semi-implicit (gravity-then-position) ordering. The stored
        // vy sequence is identical either way; only the altitude channel
        // carries the one-step lag.
        let next_x = wrapped_position_add(object.x, object.vx);
        let next_z = wrapped_position_add(object.z, object.vz);
        let next_alt = wrapped_position_add(object.alt, object.vy);
        object.vy += BULLET_GRAVITY;
        let ground_height = flight
            .as_ref()
            .map(|services| (services.terrain_height)(next_x as i32, next_z as i32) as i64);
        if ground_height
            .map(|height| next_alt <= height)
            .unwrap_or(false)
        {
            // Terminal object rescan (collision-spec §2.1):
            // on terrain contact BULL repeats the scan at the
            // old stored position - a round striking the
            // ground at the victim's feet still counts as an
            // object hit.
            if let Some((hit_index, hit_x, hit_z, hit_alt, _hit_behavior, hit_flags)) =
                ordnance_scan_with_type_profiles(
                    collision_snapshot,
                    object_index,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object.x,
                    object.z,
                    object.alt,
                    PROJECTILE_RADIUS,
                    BULLET_COLLISION_SHAPE,
                    false,
                    Some(ordnance_type_profiles),
                )
            {
                projectile_hits.push((
                    hit_index,
                    hit_x,
                    hit_z,
                    hit_alt,
                    ordnance_hit_payload(
                        ordnance_payloads,
                        object_index,
                        object.generation,
                        object.hull,
                        None,
                        hit_flags,
                    ),
                    object.vx,
                    object.vy,
                    object.vz,
                    crate::object::Behavior::Bullet,
                    object.x,
                    object.z,
                    object.alt,
                    ordnance_owner_link(ordnance_owners, object_index, object.generation),
                    object_index,
                ));
            }
            // Oracle terrain-impact path `004a8dd8`: the type-8 constructor
            // runs before kill-self-only `004aa0ba`, whether or not the
            // terminal rescan found a victim.
            *impact_effect = Some((object.x, object.z, object.alt));
        } else {
            object.x = next_x;
            object.z = next_z;
            object.alt = next_alt.min(ORACLE_ALTITUDE_CAP);
        }
    }
}

/// Terrain probe for the advanced-cannon aim solution: predicts whether a
/// cannon round fired along the solved gun attitude strikes the ground
/// before covering `reach` octagonal horizontal distance. The probe mirrors
/// the BULL tick's discrete ballistics - position integrates the
/// pre-gravity velocity, gravity then applies, and the round dies when the
/// next altitude reaches the terrain sample - but skips the object scan
/// because only terrain clearance informs the aim height. The commanded
/// (desired) servo angles stand in for the converged gun attitude; servo
/// lag between refresh quanta is transient and shared by every candidate.
#[allow(clippy::too_many_arguments)]
fn cannon_round_hits_terrain(
    terrain: &dyn Fn(i32, i32) -> i32,
    spawn_x: i64,
    spawn_z: i64,
    spawn_alt: i64,
    launcher_vx: i64,
    launcher_vy: i64,
    launcher_vz: i64,
    gun_pitch: u32,
    gun_yaw: u32,
    roll: u32,
    reach: i64,
) -> bool {
    let (impulse_x, impulse_z, impulse_y) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -BULLET_IMPULSE,
        0,
        cg_mission::TransformEntry {
            pitch: gun_pitch,
            roll,
            yaw: gun_yaw,
        },
    );
    let mut x = spawn_x;
    let mut z = spawn_z;
    let mut alt = spawn_alt;
    let vx = (launcher_vx >> 1) + i64::from(impulse_x);
    let vz = (launcher_vz >> 1) + i64::from(impulse_z);
    let mut vy = (launcher_vy >> 1) + i64::from(impulse_y);
    for _ in 0..CANNON_AIM_PROBE_TICKS {
        let next_x = wrapped_position_add(x, vx);
        let next_z = wrapped_position_add(z, vz);
        let next_alt = wrapped_position_add(alt, vy);
        vy += BULLET_GRAVITY;
        if next_alt <= i64::from(terrain(next_x as i32, next_z as i32)) {
            return true;
        }
        x = next_x;
        z = next_z;
        alt = next_alt.min(ORACLE_ALTITUDE_CAP);
        if octagonal_hdist(
            i64::from(position_delta32(x, spawn_x)),
            i64::from(position_delta32(z, spawn_z)),
        ) >= reach
        {
            return false;
        }
    }
    false
}

/// Cannon/rocket fire-control solution for one mount. The rocket channels
/// are computed from the same target geometry but are consumed only from the
/// primary mount, preserving the oracle's single rocket reference solution.
type MountFireControlSolution = (i32, i32, i32, i32);

/// Rest command for one mount: trainable off-center windows park at their
/// azimuth center, while the stock symmetric window parks at the oracle's
/// exact zero. Elevation and rocket channels park at zero before fixed-bore
/// clamping.
fn cannon_mount_rest_solution(
    mount: &crate::vehicle::CannonMountProfile,
) -> MountFireControlSolution {
    let rest_azimuth =
        ((i64::from(mount.azimuth_min) + i64::from(mount.azimuth_max)) / 2) as i32;
    (rest_azimuth, 0, 0, 0)
}

/// Apply the trainable/fixed-mount command clamp exactly as the scalar
/// oracle-compatible primary path did.
fn clamp_cannon_mount_solution(
    mount: &crate::vehicle::CannonMountProfile,
    desired_azimuth: i32,
    desired_elevation: i32,
) -> (i32, i32) {
    let clamped_azimuth = if mount.trainable {
        desired_azimuth
    } else {
        desired_azimuth.clamp(-mount.fixed_arc, mount.fixed_arc)
    };
    let clamped_elevation = if mount.trainable {
        desired_elevation
    } else {
        mount.fixed_tilt + desired_elevation.clamp(-mount.fixed_arc, mount.fixed_arc)
    };
    (clamped_azimuth, clamped_elevation)
}

/// Solve the oracle cannon/rocket fire-control geometry against one cannon
/// mount position. Moving the origin into data is behavior-neutral for the
/// primary mount and gives wing/side mounts their own parallax, lead, drop,
/// and training-limit solution.
#[allow(clippy::too_many_arguments)]
/// Reference position of the rail that the next enhanced rocket launch
/// attempt will use. The acceptance path toggles the counter before the
/// rail gate, so the pre-launch solution and HUD cue must look one slot
/// ahead rather than at the last launched station.
fn enhanced_rocket_reference_position(
    vehicle: &crate::vehicle::VehicleProfile,
    theater: cg_mission::Theater,
    hardpoint_counter: u32,
    player: &crate::object::Object,
) -> (i64, i64, i64) {
    let hardpoint_count = u32::from(vehicle.hardpoint_count).max(1);
    let rail_index = ((hardpoint_counter + 1) % hardpoint_count) as usize;
    let attachment = internal_ordnance_attachment(vehicle, rail_index, theater);
    ordnance_hardpoint_position(player, attachment)
}

/// Compute the target-depth world point represented by the enhanced rocket
/// I-beam from already-projected object state. This is read-only geometry:
/// the point starts at the next launch rail, follows the live clamped launch
/// servo direction, and uses the slant distance to the target's vertical
/// centre. A settled unsaturated solution therefore lands on the target
/// centre, while a clamped or still-settling solution remains visibly offset
/// at target depth.
pub fn enhanced_rocket_solution_point_from_state(
    vehicle: &crate::vehicle::VehicleProfile,
    theater: cg_mission::Theater,
    hardpoint_counter: u32,
    player: &crate::object::Object,
    target: &crate::object::Object,
    target_profile: CollisionProfile,
) -> Option<(i64, i64, i64)> {
    if !target.has_scan_identity() {
        return None;
    }
    let target_centre_alt = target.alt + target_profile.vertical_center();
    let (origin_x, origin_z, origin_alt) = enhanced_rocket_reference_position(
        vehicle,
        theater,
        hardpoint_counter,
        player,
    );
    let delta_x = i64::from(position_delta32(target.x, origin_x));
    let delta_z = i64::from(position_delta32(target.z, origin_z));
    let delta_alt = i64::from(position_delta32(target_centre_alt, origin_alt));
    let squared = i128::from(delta_x) * i128::from(delta_x)
        + i128::from(delta_z) * i128::from(delta_z)
        + i128::from(delta_alt) * i128::from(delta_alt);
    let distance = ((squared as u128).isqrt() as i64)
        .max(1)
        .min(i64::from(i32::MAX));
    let pitch = player
        .pitch
        .wrapping_add(player.dynamics.rocket_pitch_offset as u32);
    let yaw = player
        .yaw
        .wrapping_add(player.dynamics.rocket_yaw_offset as u32);
    let (rotated_x, rotated_z, rotated_alt) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -(distance as i32),
        0,
        cg_mission::TransformEntry {
            pitch,
            roll: 0,
            yaw,
        },
    );
    Some((
        crate::object::object_position32(origin_x + i64::from(rotated_x)),
        crate::object::object_position32(origin_z + i64::from(rotated_z)),
        crate::object::object_position32(origin_alt + i64::from(rotated_alt)),
    ))
}

fn solve_mount_fire_control(
    mount: &crate::vehicle::CannonMountProfile,
    mount_position: (i64, i64, i64),
    target_x: i64,
    target_z: i64,
    target_alt: i64,
    profile: CollisionProfile,
    target_vx: i64,
    target_vz: i64,
    target_vy: i64,
    player_alt: i64,
    player_pitch: u32,
    player_yaw: u32,
    player_roll: u32,
    player_vx: i64,
    player_vz: i64,
    player_vy: i64,
    gear_offset: i64,
    enhanced_rocket_reference: Option<(i64, i64, i64)>,
    rocket_class: bool,
    cannon_selected: bool,
    enhanced_cannon: bool,
    enhanced_rockets: bool,
    flight: Option<&FlightServices>,
) -> MountFireControlSolution {
    let (gun_x, gun_z, gun_alt) = mount_position;
    // Byte decode at LAB_004ab274: the stock horizontal fire-control
    // origin is always the cached cannon mount aa190/aa1b8. The
    // vertical origin is the cannon mount aa1e0 for non-rockets,
    // but the stock rocket branch uses airframe y + gear/underside
    // offset aa348. Enhanced rockets instead solve from the actual
    // next launch rail so the fire-control line, spawn point, and HUD
    // cue share one geometry.
    let rocket_reference = if rocket_class && enhanced_rockets {
        enhanced_rocket_reference
    } else {
        None
    };
    let (solution_x, solution_z) = rocket_reference
        .map(|(x, z, _)| (x, z))
        .unwrap_or((gun_x, gun_z));
    let base_dx = i64::from(position_delta32(target_x, solution_x));
    let base_dz = i64::from(position_delta32(target_z, solution_z));
    let mut delta_x = base_dx;
    let mut delta_z = base_dz;
    let mut horizontal_distance = octagonal_hdist(delta_x, delta_z);
    let mut flight_ticks = horizontal_distance / i64::from(BULLET_IMPULSE);
    let mut vertical_lead = 0i64;

    // Advanced-cannon host lead: the stock solution aims at the
    // lock's current centre and compensates only gravity drop.
    // Cannon rounds also inherit exactly half the launcher's
    // velocity at construction, so the intercept correction uses
    // target velocity relative to that inherited half. The first
    // stock-range time estimate produces a lead point, then two
    // deterministic fixed-point refinements re-estimate range and
    // time to the lead point. Rockets keep the oracle direct
    // line-of-sight channel and never consume this correction.
    if enhanced_cannon && !rocket_class {
        let relative_vx = target_vx - (player_vx >> 1);
        let relative_vz = target_vz - (player_vz >> 1);
        let relative_vy = target_vy - (player_vy >> 1);
        delta_x += relative_vx * flight_ticks;
        delta_z += relative_vz * flight_ticks;
        horizontal_distance = octagonal_hdist(delta_x, delta_z);
        flight_ticks = horizontal_distance / i64::from(BULLET_IMPULSE);
        delta_x = base_dx + relative_vx * flight_ticks;
        delta_z = base_dz + relative_vz * flight_ticks;
        horizontal_distance = octagonal_hdist(delta_x, delta_z);
        flight_ticks = horizontal_distance / i64::from(BULLET_IMPULSE);
        vertical_lead = relative_vy * flight_ticks;
    }

    // Cannon training limits come from the mount profile - the Comanche
    // values are the oracle's ±60° azimuth and -50°/+22° elevation
    // verbatim. The azimuth window is asymmetric-capable so off-center
    // mounts (a door gunner) train inside a shifted arc.
    let gun_azimuth_min = mount.azimuth_min;
    let gun_azimuth_max = mount.azimuth_max;
    let gun_elevation_min = mount.elevation_min;
    let gun_elevation_max = mount.elevation_max;
    let bearing = bearing32(delta_x, delta_z);
    let azimuth = bearing.wrapping_sub(player_yaw) as i32;
    // Angular windowing in center/half-width form: measuring
    // the solution as a wrapped offset from the window center
    // makes the peg edge continuous across the anti-meridian,
    // which a linear min/max clamp cannot represent for
    // off-center windows (a door gunner's rear-arc targets
    // must peg the aft edge, not the forward one). For the
    // stock symmetric window the center is zero and the
    // result is bit-identical to the plain clamp.
    let azimuth_center =
        ((i64::from(gun_azimuth_min) + i64::from(gun_azimuth_max)) / 2) as i32;
    let azimuth_half =
        ((i64::from(gun_azimuth_max) - i64::from(gun_azimuth_min)) / 2) as i32;
    let azimuth_offset = azimuth.wrapping_sub(azimuth_center);
    let desired_azimuth = azimuth_center
        .wrapping_add(azimuth_offset.clamp(-azimuth_half, azimuth_half));

    // Oracle ballistic lead: t = horizontal/0xd5552, then
    // ((t²+t)*gravity*-3)>>4. Because oracle gravity is negative
    // this is a positive/upward compensation equal in magnitude
    // to the tracer's discrete gravity drop over t ticks. The
    // oracle applies it only when the selected weapon class is
    // not rockets; the rocket branch uses the direct line of
    // sight because rockets have no launch/gravity drop in the
    // age-1..239 flight phase.
    let ballistic_lead =
        ((flight_ticks * flight_ticks + flight_ticks) * ORACLE_GRAVITY * -3) >> 4;
    let ballistic_lead = if rocket_class { 0 } else { ballistic_lead };
    let vertical_origin = if rocket_class {
        rocket_reference
            .map(|(_, _, alt)| alt)
            .unwrap_or(player_alt + gear_offset)
    } else {
        gun_alt
    };
    // Per-offset elevation solve shared by the aim-height
    // candidates and the final command. Only the vertical
    // channel depends on the aim offset; the horizontal
    // solution, time of flight, and leads are unaffected.
    let solve_elevation = |offset: i64| -> (i32, i32) {
        let altitude_delta = i64::from(position_delta32(target_alt + offset, vertical_origin))
            + ballistic_lead
            + vertical_lead;
        let (target_elevation_up, _) = elevation32(altitude_delta, horizontal_distance);
        // Object pitch and the elevation helper share the oracle
        // positive-up convention, so the line-of-sight solution is
        // compared directly with airframe attitude.
        let relative = target_elevation_up.wrapping_sub(player_pitch as i32);
        (relative, relative.clamp(gun_elevation_min, gun_elevation_max))
    };
    // Host aim-height enhancement. Rockets deliberately use the oracle
    // centre-height aim in both modes; the enhanced rocket package changes
    // launch convergence and in-flight tracking, not the target height.
    // The enhanced cannon instead probes the solved ballistic arc against
    // the terrain heightfield and raises the aim point only as far as the
    // lowest target height whose round clears the ground - the same lead
    // idea applied to a stationary target's terrain.
    let centre_offset = if !rocket_class && cannon_selected && enhanced_cannon {
        match flight {
            Some(flight) => {
                let terrain = &*flight.terrain_height;
                let clears = |offset: i64| -> bool {
                    let (_, desired_elev) = solve_elevation(offset);
                    let gun_pitch = player_pitch.wrapping_add(desired_elev as u32);
                    let gun_yaw = player_yaw.wrapping_add(desired_azimuth as u32);
                    !cannon_round_hits_terrain(
                        terrain,
                        gun_x,
                        gun_z,
                        gun_alt,
                        player_vx,
                        player_vy,
                        player_vz,
                        gun_pitch,
                        gun_yaw,
                        player_roll,
                        horizontal_distance,
                    )
                };
                let centre = profile.vertical_center();
                let top = profile.upper_extent.max(centre);
                if clears(centre) {
                    centre
                } else if !clears(top) {
                    top
                } else {
                    // Binary-search the lowest aim height whose
                    // arc clears the terrain. `hi` always holds
                    // a verified-clearing candidate even if the
                    // probe were non-monotone.
                    let mut lo = centre;
                    let mut hi = top;
                    while hi - lo > CANNON_AIM_SEARCH_PRECISION {
                        let mid = lo + (hi - lo) / 2;
                        if clears(mid) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                    hi
                }
            }
            // Without flight services the BULL tick has no
            // terrain probe and can never hit the ground, so
            // the stock centre aim stands.
            None => profile.vertical_center(),
        }
    } else {
        profile.vertical_center()
    };
    let (relative_elevation, desired_elevation) = solve_elevation(centre_offset);
    let rocket_pitch_limit = if enhanced_rockets {
        ENHANCED_ROCKET_LAUNCH_PITCH_LIMIT
    } else {
        ROCKET_PITCH_LIMIT
    };
    let desired_rocket_pitch =
        relative_elevation.clamp(-rocket_pitch_limit, rocket_pitch_limit);
    // Enhanced rockets consume the same relative-bearing solution
    // the cannon azimuth channel uses. Vertical correction may reach ±0.96°
    // because close targets produce large elevation angles; horizontal
    // correction stays within ±0.32° so aircraft alignment still matters.
    // In-flight tracking owns the residual correction. With the option off
    // the yaw clamp range collapses to zero so the desired lane - and
    // therefore the launch yaw - stays bit-identical to stock.
    let yaw_limit = if enhanced_rockets {
        ENHANCED_ROCKET_LAUNCH_YAW_LIMIT
    } else {
        0
    };
    let desired_rocket_yaw = azimuth.clamp(-yaw_limit, yaw_limit);
    (
        desired_azimuth,
        desired_elevation,
        desired_rocket_pitch,
        desired_rocket_yaw,
    )
}

impl Sim {
    /// Oracle player weapon fire control. The target solution is recomputed
    /// on the object tick; cannon positional servos and the rocket elevation
    /// launch offset then chase their commands every simulation tick. The
    /// rocket channel exists so the solution is current whenever a launch is
    /// accepted - the ROCK tick never reads it after construction. With no
    /// valid target the cannon channels return to their mounts' rest windows
    /// (exact boresight for the stock symmetric mount) and rocket commands
    /// return to zero instead of freezing wherever they last pointed.
    /// `write_desired` mirrors the oracle's placement of the target-solution
    /// lane writes inside the every-8 visibility-refresh block
    /// (004a7ec0:400-453): DAT_0047ad80/0047cd80/0047d480 change only on
    /// that quantum, while the servo chase at LAB_004ab393 runs every tick.
    /// The PLYR constructor seed (+0x2d82d80) therefore survives until the
    /// first refresh tick and the chase leaves the oracle's fixed-point
    /// residue.
    pub(in crate::sim) fn update_cannon_fire_control(&mut self, write_desired: bool) {
        let Some(player_id) = self.player else { return };
        let enhanced_rocket_reference = if self.enhanced_rockets
            && self.selected_weapon == WeaponSlot::Rockets
        {
            self.objects.get(player_id).map(|player| {
                enhanced_rocket_reference_position(
                    &self.player_vehicle,
                    self.player_theater,
                    self.hardpoint_counter,
                    player,
                )
            })
        } else {
            None
        };
        let target_snapshot = self
            .current_target
            .and_then(|id| self.objects.get(id).map(|target| (id, target)))
            // Lock validity belongs to the every-8 visibility refresh. The
            // oracle fire-control consumer has no independent hp/alive test.
            .filter(|(_, target)| target.has_scan_identity())
            .map(|(id, target)| {
                let profile = self.collision_profile_at(id.index, target);
                (
                    target.x,
                    target.z,
                    target.alt,
                    profile,
                    target.vx,
                    target.vz,
                    target.vy,
                )
            });
        let vehicle = self.player_vehicle;
        let primary_mount = vehicle.primary_cannon_mount();
        let secondary_mount = vehicle.secondary_cannon_mount;
        let player_snapshot = self.objects.get(player_id).map(|player| {
            (
                player.x,
                player.z,
                player.alt,
                player.pitch,
                player.yaw,
                player.roll,
                player.vx,
                player.vz,
                player.vy,
                player.dynamics.gear_offset as i64,
                player.dynamics.avionics_health,
                cannon_mount_position(player, &primary_mount),
                secondary_mount
                    .as_ref()
                    .map(|mount| cannon_mount_position(player, mount)),
            )
        });
        let Some((
            player_x,
            player_z,
            player_alt,
            player_pitch,
            player_yaw,
            player_roll,
            player_vx,
            player_vz,
            player_vy,
            gear_offset,
            avionics,
            primary_mount_position,
            secondary_mount_position,
        )) = player_snapshot
        else {
            return;
        };
        // Beam-rider magnetism is continuous rather than fire-control-quantum
        // state: the virtual designator follows the current live direct lock,
        // weakly and only inside its narrow raw-boresight aperture. Target-memory
        // mode deliberately receives no assistance because the beam must not be
        // guided through stale information or terrain masking.
        let beam_solution = if vehicle.beam_riding_atgm && !self.tm_memory_mode {
            target_snapshot.and_then(|(target_x, target_z, target_alt, profile, _, _, _)| {
                beam_magnetism_solution(
                    player_x,
                    player_z,
                    player_alt,
                    player_pitch,
                    player_yaw,
                    target_x,
                    target_z,
                    target_alt + profile.vertical_center(),
                )
            })
        } else {
            None
        };
        let beam_lock_available = vehicle.beam_riding_atgm
            && !self.tm_memory_mode
            && target_snapshot.is_some();
        // Off-quantum ticks keep the parked desired lanes; only the servo
        // chase below still runs. The oracle additionally wraps the
        // solution writes in the aa4b0 avionics gate (caseD 004ab24f):
        // health > 5 always writes; health <= 5 consumes one shared-RNG
        // draw and writes only when (draw & 0x3f) != 0 && health > 0.
        // Both a failed roll and an unresolved track source fall through
        // to LAB_004ab374, which zeroes the desired lanes and releases
        // the target link - so a damaged-airframe steering failure drops
        // the lock outright. The gate is reached only when the tracking
        // refresh resolved a source, which in live-link mode is the same
        // valid-target predicate as `target_snapshot` (no source → no
        // gate → no draw, but the stale link still clears).
        //
        // Rest lanes: with no lock the oracle parks the gun on boresight.
        // A mount whose azimuth window is shifted off the nose (a door
        // gunner) cannot physically rest at boresight, so the rest lane
        // is the azimuth window's center instead. For the stock symmetric
        // window the center is zero and the lanes are bit-identical to
        // the oracle's zeros.
        let rest_lanes = cannon_mount_rest_solution(&primary_mount);
        let primary_desired = write_desired
            .then(|| {
                if target_snapshot.is_some() && avionics <= 5 {
                    let draw = cg_mission::ai::advance_oracle_rng(&mut self.wind.rng);
                    if (draw & 63) == 0 || avionics <= 0 {
                        self.current_target = None;
                        return Some(rest_lanes);
                    }
                }
                Some(
                    if let Some((
                        target_x,
                        target_z,
                        target_alt,
                        profile,
                        target_vx,
                        target_vz,
                        target_vy,
                    )) = target_snapshot
                    {
                        solve_mount_fire_control(
                            &primary_mount,
                            primary_mount_position,
                            target_x,
                            target_z,
                            target_alt,
                            profile,
                            target_vx,
                            target_vz,
                            target_vy,
                            player_alt,
                            player_pitch,
                            player_yaw,
                            player_roll,
                            player_vx,
                            player_vz,
                            player_vy,
                            gear_offset,
                            enhanced_rocket_reference,
                            self.selected_weapon == WeaponSlot::Rockets,
                            self.selected_weapon == WeaponSlot::Cannon,
                            self.enhanced_cannon,
                            self.enhanced_rockets,
                            self.flight.as_ref(),
                        )
                    } else {
                        // LAB_004ab374 fall-through: an unresolved source releases
                        // a stale link (dead/unflagged target or dangling id).
                        self.current_target = None;
                        rest_lanes
                    },
                )
            })
            .flatten();

        // Mount one receives the same every-8 command quantum. Independent
        // mounts solve from their own attachment position; slaved mounts copy
        // the primary cannon solution before the final per-mount clamp below.
        // Rocket channels are deliberately not taken from this tuple - they
        // remain the primary/reference solution everywhere.
        let secondary_desired = write_desired
            .then(|| {
                let mount = secondary_mount?;
                let mount_position = secondary_mount_position?;
                let solution = if self.current_target.is_none() {
                    cannon_mount_rest_solution(&mount)
                } else if let Some((target_x, target_z, target_alt, profile, target_vx, target_vz, target_vy)) = target_snapshot {
                    if mount.aim == crate::vehicle::CannonMountAim::SlaveToPrimary {
                        primary_desired
                            .map(|(azimuth, elevation, _, _)| (azimuth, elevation, 0, 0))
                            .unwrap_or_else(|| cannon_mount_rest_solution(&mount))
                    } else {
                        solve_mount_fire_control(
                            &mount,
                            mount_position,
                            target_x,
                            target_z,
                            target_alt,
                            profile,
                            target_vx,
                            target_vz,
                            target_vy,
                            player_alt,
                            player_pitch,
                            player_yaw,
                            player_roll,
                            player_vx,
                            player_vz,
                            player_vy,
                            gear_offset,
                            enhanced_rocket_reference,
                            self.selected_weapon == WeaponSlot::Rockets,
                            self.selected_weapon == WeaponSlot::Cannon,
                            self.enhanced_cannon,
                            self.enhanced_rockets,
                            self.flight.as_ref(),
                        )
                    }
                } else {
                    cannon_mount_rest_solution(&mount)
                };
                Some(solution)
            })
            .flatten();
        let active_side_mount = if write_desired
            && vehicle.cannon_battery_mode == crate::vehicle::CannonBatteryMode::SideExclusive
            && vehicle.cannon_mount_count() > 1
            && self.current_target.is_some()
        {
            target_snapshot.map(|(target_x, target_z, _, _, _, _, _)| {
                let delta_x = i64::from(position_delta32(target_x, player_x));
                let delta_z = i64::from(position_delta32(target_z, player_z));
                let bearing = bearing32(delta_x, delta_z).wrapping_sub(player_yaw) as i32;
                // Negative oracle azimuth is right of the nose. The primary
                // mount is the right-side mount on side-exclusive batteries;
                // exact boresight defaults right as well.
                if bearing <= 0 { 0 } else { 1 }
            })
        } else {
            None
        };

        if let Some(player) = self.objects.get_mut(player_id) {
            let dynamics = &mut player.dynamics;
            if let Some((desired_azimuth, desired_elevation, desired_rocket_pitch, desired_rocket_yaw)) = primary_desired {
                // Fixed-gun airframes clamp both cannon servo commands to
                // the bore: the positional chase then converges the gun to
                // zero azimuth articulation, with any configured fixed
                // boresight tilt standing in for zero elevation, so rounds
                // leave on the tilted bore. A nonzero fixed arc lets the
                // fire-control solution steer the bore by a few degrees in
                // every direction - the flexible-mount fine aim real
                // mostly-fixed chin guns carry - with elevation centered
                // on the tilt so the rest position stays the bore exactly.
                // Rocket aim offsets are independent of gun articulation
                // and stay live either way.
                let (clamped_azimuth, clamped_elevation) = clamp_cannon_mount_solution(
                    &primary_mount,
                    desired_azimuth,
                    desired_elevation,
                );
                dynamics.set_desired_cannon_servos(0, clamped_azimuth, clamped_elevation);
                dynamics.desired_rocket_pitch_offset = desired_rocket_pitch;
                dynamics.desired_rocket_yaw_offset = desired_rocket_yaw;
            }
            if let (Some(mount), Some((desired_azimuth, desired_elevation, _, _))) =
                (secondary_mount, secondary_desired)
            {
                let (clamped_azimuth, clamped_elevation) = if mount.aim
                    == crate::vehicle::CannonMountAim::SlaveToPrimary
                {
                    let primary = dynamics.cannon_servos(0);
                    (primary.desired_azimuth, primary.desired_elevation)
                } else {
                    clamp_cannon_mount_solution(&mount, desired_azimuth, desired_elevation)
                };
                dynamics.set_desired_cannon_servos(1, clamped_azimuth, clamped_elevation);
            }
            if let Some(active_mount) = active_side_mount {
                dynamics.active_cannon_mount = active_mount;
            }
            let mut beam_flags = if vehicle.beam_riding_atgm {
                crate::helicopter_dynamics::BEAM_FLAG_CAPABLE
            } else {
                0
            };
            if beam_lock_available {
                beam_flags |= crate::helicopter_dynamics::BEAM_FLAG_LOCK;
            }
            if let Some((_, _, snapped)) = beam_solution {
                beam_flags |= crate::helicopter_dynamics::BEAM_FLAG_ASSIST;
                if snapped {
                    beam_flags |= crate::helicopter_dynamics::BEAM_FLAG_SNAP;
                }
            }
            dynamics.beam_flags = beam_flags;
            let (desired_beam_pitch, desired_beam_yaw) =
                beam_solution.map(|(pitch, yaw, _)| (pitch, yaw)).unwrap_or((0, 0));
            dynamics.desired_beam_pitch_offset = desired_beam_pitch;
            dynamics.desired_beam_yaw_offset = desired_beam_yaw;
            crate::sim::chase_player_weapon_servos(dynamics, self.enhanced_rockets);
        }
    }

    /// Target-depth world point represented by the enhanced rocket I-beam.
    /// The point starts at the same next-rail reference used by enhanced
    /// fire control, follows the live clamped launch servo direction, and
    /// uses the slant distance to the locked target's vertical centre. When
    /// the servo has settled on an unsaturated solution it therefore lands
    /// on that target centre; a clamped or still-settling solution remains
    /// visibly offset at target depth. Presentation consumes this as a
    /// read-only cue. Stock mode and the no-lock case return `None` so the
    /// oracle direction projection remains unchanged.
    pub fn enhanced_rocket_solution_point(&self) -> Option<(i64, i64, i64)> {
        if !self.enhanced_rockets || self.selected_weapon != WeaponSlot::Rockets {
            return None;
        }
        // The solution point follows the helicopter launch-servo lanes
        // (rocket pitch/yaw offsets driven by the aircraft fire-control
        // machinery). Ground platforms never drive those servos - their
        // rockets track purely in flight - so the point would project
        // stale helicopter math wildly off the barrel aim. The ground
        // I-beam stays on the hull-stacked turret projection instead.
        if self.player_platform.is_ground() {
            return None;
        }
        let player = self.objects.get(self.player?)?;
        let target_id = self.current_target?;
        let target = self.objects.get(target_id)?;
        if !target.has_scan_identity() {
            return None;
        }
        let profile = self.collision_profile_at(target_id.index, target);
        enhanced_rocket_solution_point_from_state(
            &self.player_vehicle,
            self.player_theater,
            self.hardpoint_counter,
            player,
            target,
            profile,
        )
    }
}
