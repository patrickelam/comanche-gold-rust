use super::*;
use crate::object::object_flags;
use cg_mission::position_units_for_feet as feet;

/// Ordnance narrow phase - collision-spec §1.3: the intersection of the
/// coarse radius-cube prefilter (sum of the victim and projectile per-object
/// radii, strict pseudoabs comparisons) and the refined upright octagonal
/// cylinder with vertical interval overlap. Endpoint-only by construction;
/// there is no swept volume anywhere in the oracle.
#[allow(clippy::too_many_arguments)]
fn ordnance_cylinder_hit(
    delta_x: i64,
    delta_z: i64,
    altitude_delta: i64,
    victim: CollisionProfile,
    projectile_radius: i64,
    projectile_shape: OrdnanceCollisionShape,
    expanded_terminal: bool,
) -> bool {
    // Coarse cube: r = radius[victim] + radius[projectile], or the expanded
    // terminal variant r = 3*radius[projectile] + radius[victim] that
    // HELL/Sidewinder use for the terrain-impact object test (`0044ff35`).
    let combined_radius = if expanded_terminal {
        3 * projectile_radius + victim.coarse_radius
    } else {
        victim.coarse_radius + projectile_radius
    };
    if !(pseudoabs(delta_x) < combined_radius
        && pseudoabs(delta_z) < combined_radius
        && pseudoabs(altitude_delta) < combined_radius)
    {
        return false;
    }
    if expanded_terminal {
        // Byte-exact `0044ff35`: the HELL/Sidewinder terrain-contact object
        // scan is only the expanded x/y/z cube above. It does not continue
        // into the strict scan's type-radius octagonal cylinder or vertical
        // type-extent interval test.
        return true;
    }
    // Refined horizontal octagonal cylinder. Both radii are type-record
    // +0x90 values; the hard-coded projectile radius override feeds only the
    // coarse per-object radius cube above.
    if octagonal_hdist(delta_x, delta_z) > victim.horizontal_radius + projectile_shape.horizontal_radius {
        return false;
    }
    // Oracle vertical overlap at 0044fe20..0044fe4f is directional and
    // one-sided, not a symmetric two-endpoint interval test. With dy positive
    // (subject origin above victim origin), only the subject type's lower
    // extent is compared with the victim upper extent; with dy negative the
    // subject upper extent is compared with the victim lower extent.
    if altitude_delta >= 0 {
        altitude_delta + projectile_shape.lower_extent <= victim.upper_extent
    } else {
        altitude_delta + projectile_shape.upper_extent >= victim.lower_extent
    }
}

/// Projectile-radius constants in object units, byte-verified spawn
/// overrides of the oracle per-object radius array (collision-spec §2.3):
/// BULL/ROCK hardcode `0xaaaa8`, the generic missile spawn
/// `004a846d` hardcodes `0xffffc`. These overrides feed only the coarse
/// radius cube; the refined cylinder still uses the projectile type record.
pub const PROJECTILE_RADIUS: i64 = feet(8);
pub const MISSILE_RADIUS: i64 = feet(12);

/// Type-record collision geometry of an ordnance template. The coarse
/// radius is deliberately absent: projectile spawn paths overwrite that
/// per-object radius with the hard-coded constants above. These values are
/// the byte-extracted first-part `+0x90/+0x98/+0x9c` fields after the
/// oracle binder's signed `×0x15555 >> 16` conversion.
#[derive(Debug, Clone, Copy)]
pub struct OrdnanceCollisionShape {
    pub horizontal_radius: i64,
    pub lower_extent: i64,
    pub upper_extent: i64,
}

/// BULLET.3DO first part: horizontal radius 251279, vertical span
/// -16642..=9902 object units.
pub const BULLET_COLLISION_SHAPE: OrdnanceCollisionShape = OrdnanceCollisionShape {
    horizontal_radius: 251_279,
    lower_extent: -16_642,
    upper_extent: 9_902,
};

/// ROCK_H.3DO first part: horizontal radius 429706, vertical span
/// -21568..=23785 object units.
pub const ROCKET_COLLISION_SHAPE: OrdnanceCollisionShape = OrdnanceCollisionShape {
    horizontal_radius: 429_706,
    lower_extent: -21_568,
    upper_extent: 23_785,
};

/// HELL_H.3DO first part, shared by Hellfire and Sidewinder type index 6:
/// horizontal radius 914952, vertical span -57240..=57715 object units.
pub const HELLFIRE_COLLISION_SHAPE: OrdnanceCollisionShape = OrdnanceCollisionShape {
    horizontal_radius: 914_952,
    lower_extent: -57_240,
    upper_extent: 57_715,
};

/// STNG_H.3DO first part, Stinger type index 1: horizontal radius 412847,
/// vertical span -35078..=35426 object units.
pub const STINGER_COLLISION_SHAPE: OrdnanceCollisionShape = OrdnanceCollisionShape {
    horizontal_radius: 412_847,
    lower_extent: -35_078,
    upper_extent: 35_426,
};

/// Byte-extracted collision slice of an explosion effect's fixed type
/// record (collision-spec §6.2): `coarse_radius` is type+0xa8 as copied
/// verbatim into the per-object radius array by the common effect spawn
/// tail `004a8775`; `horizontal_radius`/`lower_extent`/`upper_extent` are
/// type+0x90/+0x98/+0x9c derived from the first-part 3DO header bounds
/// through the oracle binder's signed `×0x15555 >> 16` conversion. These
/// feed the blast pulse's `0044fccd` cylinder scan - the octagonal
/// horizontal test sums explosion and victim radii, so large victims
/// (ships, buildings) catch blast pulses across their whole hull.
pub(in crate::sim) fn effect_collision_profile(kind: crate::weapons::EffectKind) -> CollisionProfile {
    match kind {
        // NUKE2.3DO header [6292132,-44896,5615947,-52,0,-2837617,2823226].
        crate::weapons::EffectKind::NukeBoom => CollisionProfile {
            coarse_radius: 6_086_475,
            horizontal_radius: 3_783_474,
            lower_extent: -59_862,
            upper_extent: 7_487_900,
            half_length: 3_783_474,
            half_width: 3_783_474,
        },
        // AIRBOOM.3DO header [1390229,-983040,983040,0,0,-983040,983040].
        crate::weapons::EffectKind::AirBoom => CollisionProfile {
            coarse_radius: 1_582_173,
            horizontal_radius: 1_310_715,
            lower_extent: -1_310_715,
            upper_extent: 1_310_715,
            half_length: 1_310_715,
            half_width: 1_310_715,
        },
        // DIRTBOOM.3DO header [2473062,0,2097152,0,0,-1310720,786432].
        crate::weapons::EffectKind::DirtBoom => CollisionProfile {
            coarse_radius: 2_522_511,
            horizontal_radius: 1_747_620,
            lower_extent: 0,
            upper_extent: 2_796_192,
            half_length: 1_747_620,
            half_width: 1_747_620,
        },
        // DUST.3DO header [2713222,-458752,2162688,0,0,-1638400,983040].
        crate::weapons::EffectKind::DustBoom => CollisionProfile {
            coarse_radius: 2_901_070,
            horizontal_radius: 2_184_525,
            lower_extent: -611_667,
            upper_extent: 2_883_573,
            half_length: 2_184_525,
            half_width: 2_184_525,
        },
        // WETU.3DO header [1955081,-524288,1572864,0,327406,-983040,1114112].
        crate::weapons::EffectKind::WetBoom => CollisionProfile {
            coarse_radius: 2_046_120,
            horizontal_radius: 1_485_477,
            lower_extent: -699_048,
            upper_extent: 2_097_144,
            half_length: 1_485_477,
            half_width: 1_485_477,
        },
        // Non-blast effects never enter the pulse path; the compact visual
        // bodies share the small legacy stand-in.
        _ => CollisionProfile {
            coarse_radius: 30 * 87_381,
            horizontal_radius: 30 * 87_381,
            lower_extent: -30 * 87_381,
            upper_extent: 30 * 87_381,
            half_length: 30 * 87_381,
            half_width: 30 * 87_381,
        },
    }
}

/// First-hit object collision scan for ordnance - collision-spec §1.2:
/// the oracle scan terminates on the first victim in scan order, ignores
/// the owner-link object and non-collidable ordnance/effect objects, and
/// applies no response itself. `expanded_terminal` selects the simpler
/// `3*radius[projectile] + radius[victim]` cube of the HELL/Sidewinder
/// terrain-impact scan variant.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn ordnance_scan(
    snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    self_index: u32,
    owner_index: i64,
    subject_x: i64,
    subject_z: i64,
    subject_alt: i64,
    projectile_radius: i64,
    expanded_terminal: bool,
) -> Option<(u32, i64, i64, i64, crate::object::Behavior, u32)> {
    ordnance_scan_with_type_profiles(
        snapshot,
        self_index,
        owner_index,
        subject_x,
        subject_z,
        subject_alt,
        projectile_radius,
        HELLFIRE_COLLISION_SHAPE,
        expanded_terminal,
        None,
    )
}

/// Ordnance scan with the victim object's registered type-record collision
/// slice. Mission objects therefore use their real type+0xa8/+0x90/+0x98/+0x9c
/// values; unregistered compatibility objects keep the behavior-shaped
/// fallback. The projectile side is likewise its byte-extracted first-part
/// type geometry; only the coarse cube uses the hard-coded spawn radius.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn ordnance_scan_with_type_profiles(
    snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    self_index: u32,
    owner_index: i64,
    subject_x: i64,
    subject_z: i64,
    subject_alt: i64,
    projectile_radius: i64,
    projectile_shape: OrdnanceCollisionShape,
    expanded_terminal: bool,
    type_profiles: Option<&std::collections::HashMap<u32, CollisionProfile>>,
) -> Option<(u32, i64, i64, i64, crate::object::Behavior, u32)> {
    for &(candidate_index, candidate_x, candidate_z, candidate_alt, candidate_behavior, candidate_flags) in
        snapshot
    {
        if candidate_index == self_index
            || (!expanded_terminal && candidate_index as i64 == owner_index)
            || candidate_flags & object_flags::COLLIDABLE == 0
            || candidate_behavior.is_ordnance()
            || candidate_behavior == crate::object::Behavior::Effect
        {
            continue;
        }
        let delta_x = i64::from(position_delta32(subject_x, candidate_x));
        let delta_z = i64::from(position_delta32(subject_z, candidate_z));
        let altitude_delta = i64::from(position_delta32(subject_alt, candidate_alt));
        let victim = type_profiles
            .and_then(|profiles| profiles.get(&candidate_index).copied())
            .unwrap_or_else(|| CollisionProfile::fallback(candidate_behavior));
        if ordnance_cylinder_hit(
            delta_x,
            delta_z,
            altitude_delta,
            victim,
            projectile_radius,
            projectile_shape,
            expanded_terminal,
        ) {
            return Some((
                candidate_index,
                candidate_x,
                candidate_z,
                candidate_alt,
                candidate_behavior,
                candidate_flags,
            ));
        }
    }
    None
}

/// First-hit result of the oracle `0044fccd` neighbor scan for callers that
/// must reproduce the x-sorted cursor order and the stale per-slot rank seed
/// (`DAT_0044dba8`). Unlike `ordnance_scan_with_type_profiles` this walks the
/// rebuilt-sorted table forward then backward from the seeded cursor and
/// returns the first cylinder hit in that order; the caller applies its own
/// owner-link rule to that single result, exactly like the oracle callers
/// which test `hit_object(esi) != owner_link` after the scan returns.
///
/// `subject_rank_seed` is the raw one-based rank cell the oracle prein-
/// crements into a zero-based x-key table index; a zero seed starts the skip
/// loop at table entry 1. `xsort_entries` are `(x dword, slot)` pairs from
/// the last `0044fba8` rebuild and may be stale by up to fifteen ticks.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn neighbor_scan_first_hit(
    snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    type_profiles: Option<&std::collections::HashMap<u32, CollisionProfile>>,
    xsort_entries: &[(u32, u32)],
    subject_rank_seed: u32,
    self_index: u32,
    subject_x: i64,
    subject_z: i64,
    subject_alt: i64,
    subject_radius: i64,
    subject_shape: OrdnanceCollisionShape,
) -> Option<(u32, i64, i64, i64, crate::object::Behavior, u32)> {
    let entry_count = xsort_entries.len();
    if entry_count == 0 {
        return None;
    }
    // 0044fccc..0044fce0: the stored one-based rank is preincremented and
    // the raw value indexes the x-key table in the unsigned
    // `subject_x >= table_x` skip loop; four is then added because the scan
    // cursor addresses the padded ring whose guards duplicate the tail/head.
    let mut forward_index = subject_rank_seed as usize + 1;
    let subject_x_key = subject_x as u32;
    while forward_index < entry_count && subject_x_key >= xsort_entries[forward_index].0 {
        forward_index += 1;
    }
    let start_cursor = forward_index + 4;
    let ring_index = |cursor: usize| {
        // Same guard-ring layout as the WING scan: for count >= 6 the low
        // guard is sourced one slot earlier than a naive tail copy, so the
        // five highest-x entries are not repeated by the backward wrap.
        if entry_count >= 6 {
            if cursor < 5 {
                entry_count + cursor - 6
            } else if cursor < entry_count + 5 {
                cursor - 5
            } else {
                cursor - (entry_count + 5)
            }
        } else {
            (cursor as isize - 5).rem_euclid(entry_count as isize) as usize
        }
    };
    enum Step {
        Skip,
        WindowBreak,
        Hit(u32, i64, i64, i64, crate::object::Behavior, u32),
    }
    let test_candidate = |slot: u32| -> Step {
        if slot == self_index {
            return Step::Skip;
        }
        let Ok(position) = snapshot.binary_search_by_key(&slot, |row| row.0) else {
            return Step::Skip;
        };
        let (candidate_index, candidate_x, candidate_z, candidate_alt, candidate_behavior, candidate_flags) =
            snapshot[position];
        if candidate_flags & object_flags::COLLIDABLE == 0 {
            return Step::Skip;
        }
        // 0044feba..0044fec7: the live victim-x broad-phase window is
        // unsigned and terminates the scan before the narrow predicate.
        if pseudoabs32(position_delta32(candidate_x, subject_x)) > cg_mission::position_units_for_feet(300) as u32 {
            return Step::WindowBreak;
        }
        let delta_x = i64::from(position_delta32(subject_x, candidate_x));
        let delta_z = i64::from(position_delta32(subject_z, candidate_z));
        let altitude_delta = i64::from(position_delta32(subject_alt, candidate_alt));
        let victim = type_profiles
            .and_then(|profiles| profiles.get(&candidate_index).copied())
            .unwrap_or_else(|| CollisionProfile::fallback(candidate_behavior));
        if ordnance_cylinder_hit(
            delta_x,
            delta_z,
            altitude_delta,
            victim,
            subject_radius,
            subject_shape,
            false,
        ) {
            return Step::Hit(
                candidate_index,
                candidate_x,
                candidate_z,
                candidate_alt,
                candidate_behavior,
                candidate_flags,
            );
        }
        Step::Skip
    };
    // Forward pass: cursors start_cursor..count+10, nearest-above first,
    // wrapping through the head guards; stops on the x window.
    for cursor in start_cursor..(entry_count + 10) {
        match test_candidate(xsort_entries[ring_index(cursor)].1) {
            Step::Hit(hit_index, hit_x, hit_z, hit_alt, hit_behavior, hit_flags) => {
                return Some((hit_index, hit_x, hit_z, hit_alt, hit_behavior, hit_flags));
            }
            Step::WindowBreak => break,
            Step::Skip => continue,
        }
    }
    // Backward pass: one cursor below the same seed down to cursor 0,
    // covering lower-x neighbors then the high guard tail; same window stop.
    let mut cursor = (start_cursor as isize - 1).min((entry_count + 9) as isize);
    while cursor >= 0 {
        match test_candidate(xsort_entries[ring_index(cursor as usize)].1) {
            Step::Hit(hit_index, hit_x, hit_z, hit_alt, hit_behavior, hit_flags) => {
                return Some((hit_index, hit_x, hit_z, hit_alt, hit_behavior, hit_flags));
            }
            Step::WindowBreak => break,
            Step::Skip => cursor -= 1,
        }
    }
    None
}
