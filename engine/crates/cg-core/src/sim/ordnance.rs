use super::*;
use crate::object::object_flags;
use cg_mission::oracle_angle_degrees_signed as degrees;

mod beam;
mod collision;
mod effects;
mod fire;
mod guided;
mod gun;
mod resolve;
mod rocket;

pub use collision::{
    OrdnanceCollisionShape, BULLET_COLLISION_SHAPE, HELLFIRE_COLLISION_SHAPE, MISSILE_RADIUS,
    PROJECTILE_RADIUS, ROCKET_COLLISION_SHAPE, STINGER_COLLISION_SHAPE,
};
pub use beam::BEAM_SNAP_CONE;
pub(in crate::sim) use beam::{
    beam_guidance_solution, beam_magnetism_solution, BeamLauncherState, BEAM_RIDER_THRUST,
    BEAM_SERVO_BAND, BEAM_SERVO_SLEW, BEAM_STEER_BAND, BEAM_STEER_SLEW,
};
pub(super) use collision::{
    effect_collision_profile, neighbor_scan_first_hit, ordnance_scan_with_type_profiles,
};
#[cfg(test)]
pub(super) use collision::ordnance_scan;
pub(super) use effects::tick_effect_object;
pub use fire::cannon_fire_cadence_window;
pub(in crate::sim) use fire::BAY_RAIL_LIMIT;
pub(super) use guided::{tick_hellfire_object, tick_stinger_object};
pub use gun::{
    chase_player_weapon_servos, direct_fire_ballistic_drop, enhanced_rocket_solution_point_from_state,
};
#[allow(unused_imports)]
pub(super) use gun::{
    bullet_impact_effect_object, chase_gun_servo, tick_bullet_object, BULLET_GRAVITY,
    BULLET_IMPULSE, BULLET_PAYLOAD, GUN_AZIMUTH_SLEW, GUN_ELEVATION_SLEW, GUN_SERVO_BAND,
};
#[allow(unused_imports)]
pub(super) use rocket::{
    tick_projectile_object, ENHANCED_ROCKET_LAUNCH_PITCH_LIMIT,
    ENHANCED_ROCKET_LAUNCH_YAW_LIMIT, ENHANCED_ROCKET_SLEW,
    ROCKET_GUIDANCE_BAND, ROCKET_GUIDANCE_SLEW, ROCKET_PITCH_BAND, ROCKET_PITCH_LIMIT,
    ROCKET_PITCH_SLEW, ROCKET_SOFT_LEAD_MAX_TICKS, ROCKET_SOFT_LEAD_SPEED,
};

/// Oracle hard altitude cap applied to integrated ordnance altitudes.
const ORACLE_ALTITUDE_CAP: i64 = (1 << 27) - 1;
/// Cosmetic nose-drop lower pitch bound in the oracle positive-nose-up
/// angle convention.
const NOSE_DROP_PITCH_FLOOR: i32 = -degrees(70);

/// Deferred object-hit record shared by the ordnance scan and resolution
/// phases. The positional field order is part of the existing queue encoding.
pub(super) type ProjectileHit = (
    u32,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    i64,
    crate::object::Behavior,
    i64,
    i64,
    i64,
    i64,
    u32,
);

/// Deferred terrain-impact record shared by the ordnance scan and
/// resolution phases.
pub(super) type GroundImpact = (i64, i64, i64, crate::object::Behavior, i64, u32);

/// Read the oracle parallel owner-link lane for an ordnance object.
fn ordnance_owner_link(
    ordnance_owners: &std::collections::HashMap<u64, u32>,
    object_index: u32,
    generation: u32,
) -> i64 {
    ordnance_owners
        .get(&object_key(object_index, generation))
        .copied()
        .map(|owner| owner as i64)
        .unwrap_or(-1)
}

/// Select the direct-hit payload for one victim. Stock ordnance has no
/// payload-table entry and keeps its constructor hitpoints (plus the
/// Stinger family's airborne-target override). Player ground weapons may
/// carry explicit air/ground lethality independently of their projectile
/// behavior family.
fn ordnance_hit_payload(
    ordnance_payloads: &std::collections::HashMap<u64, crate::vehicle::GroundWeaponDamage>,
    object_index: u32,
    generation: u32,
    stock_payload: i64,
    stock_airborne_payload: Option<i64>,
    victim_flags: u32,
) -> i64 {
    let custom = ordnance_payloads.get(&object_key(object_index, generation)).copied();
    if victim_flags & object_flags::AIRBORNE != 0 {
        custom
            .map(|damage| damage.air)
            .or(stock_airborne_payload)
            .unwrap_or(stock_payload)
    } else {
        custom.map(|damage| damage.ground).unwrap_or(stock_payload)
    }
}

/// Apply one cosmetic nose-drop step with the oracle's floor test and
/// wrapping pitch-lane write.
fn apply_cosmetic_nose_drop(pitch: &mut u32, step: i32) {
    let current = *pitch as i32;
    if current > NOSE_DROP_PITCH_FLOOR {
        *pitch = current.wrapping_sub(step) as u32;
    }
}

/// Death-path constructors the oracle runs inside the dying ordnance
/// object's ascending-scan turn: the five-chunk burst (`004a90fd` STGR;
/// `004a9503`/`004a98c3` HELL/Sidewinder), the typed impact effect
/// (`004a86dc` template spawn at `004a9163`), and the terrain land/water
/// explosion (`004a863a`). Queuing them keyed on the emitter slot lets the
/// scan-point drain run the real constructors while slots the ascending
/// pass has not yet reached are still occupied - and while each
/// constructor's master-RNG draws still land at the dying object's scan
/// position.
pub(super) enum ScanPointCtor {
    /// `004386d1` × `AIRBORNE_DEATH_FIRST_DEBRIS`; `parent` is the dying
    /// projectile's slot (the `DAT_0048ad80` owner lane each chunk stores).
    DebrisBurst {
        x: i64,
        z: i64,
        alt: i64,
        vx: i64,
        vy: i64,
        vz: i64,
        parent: u32,
    },
    /// `004a86dc` typed effect - 0xb AIRBOOM for object impacts, type 9
    /// NUKEBOOM with the blast-tick install for HELL/Sidewinder.
    TypedEffect {
        kind: crate::weapons::EffectKind,
        x: i64,
        z: i64,
        alt: i64,
        damaging: bool,
        owner: i64,
    },
    /// `004a863a` land/water explosion on a terrain impact; the kind is
    /// resolved at the drain (`NUKEBOOM` for HELL, theater land/water
    /// otherwise).
    LandExplosion { hell: bool, x: i64, z: i64, alt: i64, owner: i64 },
}

/// Deferred events produced while integrating objects in ascending object
/// order. Damage, non-BULL impact effects, smoke insertion, sound queuing,
/// and blast resolution remain post-loop compatibility phases. BULL impact
/// effects are deliberately absent here: oracle evidence places that constructor
/// inside the scan before projectile retirement.
pub(super) struct ObjectPhaseEvents {
    pub(super) projectile_hits: Vec<ProjectileHit>,
    pub(super) ground_impacts: Vec<GroundImpact>,
    pub(super) blast_pulses: Vec<(u32, i64, i64, i64, i64, CollisionProfile, i64)>,
    /// Smoke/effect objects queued during an object's ascending-scan turn.
    /// The leading `u32` is the emitting object's slot - the oracle
    /// constructs these inline inside the emitting object's behavior call,
    /// so children claiming higher slots receive their first behavior tick
    /// later in the same scan pass.
    pub(super) smoke_spawns: Vec<(u32, crate::object::Object)>,
    /// Effect objects requiring the oracle parallel owner-link lane. This is
    /// separate from ordinary smoke because ownership is metadata outside
    /// the flat object struct; the trailing `u32` is the emitter slot used
    /// for the same constructor-visibility ordering as `smoke_spawns`.
    pub(super) owned_effect_spawns: Vec<(crate::object::Object, i64, u32)>,
    /// Death-path constructor ops queued by a dying ordnance object's own
    /// tick. The leading `u32` is the dying object's slot - the oracle runs
    /// these constructors inside its behavior call, so the children claim
    /// table slots while later-scan slots are still occupied.
    pub(super) scan_point_ctors: Vec<(u32, ScanPointCtor)>,
    pub(super) positional_sounds: Vec<PositionalSoundEvent>,
    /// Slot indices whose allocator-visible retirement was observed during
    /// this object's own ascending-scan turn. The end-of-tick retirement
    /// sweep uses this set to avoid double-recording lifecycle events.
    pub(super) retired_object_indices: Vec<u32>,
}

impl Sim {
    /// Prepare the immutable ordnance/NPC scan inputs for one object pass.
    /// The snapshots intentionally use pre-integration object state because
    /// NPC AI and the ordnance collision scans consume that oracle-shaped
    /// snapshot while the mutable ascending scan is in progress.
    #[allow(clippy::type_complexity)]
    pub(super) fn prepare_object_phase_ordnance_scans(
        &self,
    ) -> (
        Vec<(u32, i64, i64, i64, crate::object::Behavior, u32)>,
        std::collections::HashMap<u32, CollisionProfile>,
    ) {
        let collision_snapshot: Vec<(u32, i64, i64, i64, crate::object::Behavior, u32)> = self
            .objects
            .iter_indexed()
            .filter(|(_, object)| object.has_live_flags_byte())
            .map(|(index, object)| (index, object.x, object.z, object.alt, object.behavior, object.flags))
            .collect();
        // Oracle type records are per-object pointers. Guidance and weapon
        // solutions must read the target object's current type+0x94 centre,
        // so snapshot those exact profiles before the mutable object pass.
        let ordnance_type_profiles: std::collections::HashMap<u32, CollisionProfile> = self
            .objects
            .iter_indexed()
            .filter(|(_, object)| object.has_live_flags_byte())
            .map(|(index, object)| (index, self.collision_profile_at(index, object)))
            .collect();
        (collision_snapshot, ordnance_type_profiles)
    }

    /// Oracle `0044fba8` neighbor-table rebuild. `sim_frame_step` tests
    /// `DAT_00449b18` before storing `tick + 1` into it for the object loop,
    /// so the builder runs during the frame whose object-phase tick label is
    /// one more than a multiple of sixteen. `Sim::tick` still holds the
    /// pre-increment value during the object phase, so the rebuild gate is
    /// `tick & 0xf == 0` here; between rebuilds the sorted x keys and the
    /// per-slot rank seeds are stale, which is observable for objects
    /// spawned mid-window. The builder inserts collidable objects
    /// (flag bit `0x02`) in ascending slot order and the gap sort never
    /// swaps equal keys, so a stable sort by the x dword reproduces the
    /// table exactly.
    pub(super) fn refresh_neighbor_xsort(
        &mut self,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) {
        if self.tick & 15 != 0 {
            return;
        }
        // Oracle `0044fba8` inserts only collidable slots - the live flags
        // byte bit `0x02` - into the x-key table, and `rep stosd` zeroes all
        // 0x800 rank seeds before the fresh one-based ranks are written, so
        // a slot without a collidable entry scans from seed zero.
        let mut entries: Vec<(u32, u32)> = collision_snapshot
            .iter()
            .filter(|&&(_, _, _, _, _, flags)| flags & object_flags::COLLIDABLE != 0)
            .map(|&(index, x, _, _, _, _)| (x as u32, index))
            .collect();
        entries.sort_by(|left, right| left.0.cmp(&right.0).then(right.1.cmp(&left.1)));
        self.neighbor_xsort_ranks.clear();
        for (position, &(_, index)) in entries.iter().enumerate() {
            self.neighbor_xsort_ranks
                .insert(index, position as u32 + 1);
        }
        self.neighbor_xsort_entries = entries;
    }

    /// End-of-tick retirement sweep for kill-self edges produced outside
    /// the ascending object scan - deferred ordnance/effect insertion,
    /// projectile/ground/blast resolution, destruction bookkeeping, and
    /// death-state processing all run after the per-slot turn checks. The
    /// oracle profiler's retire breakpoint is anchored inside the BULL
    /// impact path, so effect TTL deactivation - which clears the activity
    /// byte through the BOOM update rather than that call site - produces
    /// no lifecycle event and is excluded here. Slots already recorded
    /// during their own scan turn are skipped through `already_recorded`.
    pub(super) fn record_post_scan_object_retirements(
        &mut self,
        live_at_tick_start: &[bool],
        already_recorded: &[u32],
    ) {
        for index in 0..self.objects.len() as u32 {
            let was_live = live_at_tick_start
                .get(index as usize)
                .copied()
                .unwrap_or(false);
            if !was_live || already_recorded.contains(&index) {
                continue;
            }
            let retired = self
                .objects
                .get_index(index)
                .map(|object| {
                    !object.has_live_flags_byte()
                        && object.behavior != crate::object::Behavior::Effect
                })
                .unwrap_or(false);
            if retired {
                self.objects.record_lifecycle_retirement(index);
                // A rocket retired outside its own scan turn (blast/damage
                // tails) drops its launch lock here; the (index, generation)
                // key can never resolve again.
                if let Some(generation) =
                    self.objects.get_index(index).map(|object| object.generation)
                {
                    self.rocket_guidance.remove(&object_key(index, generation));
                }
            }
        }
    }
}
