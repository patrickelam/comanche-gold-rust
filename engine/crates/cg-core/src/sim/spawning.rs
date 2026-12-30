use super::*;
use crate::object::object_flags;

/// Guided-missile per-object state - the independent analogue of the
/// oracle's parallel guidance arrays (guided-weapons-spec). Angle fields
/// use the oracle's 2^32-turn units, positive pitch nose-up - the same
/// convention as object attitude.
#[derive(Debug, Clone, Copy)]
pub struct MissileState {
    /// Target object arena index inherited at spawn (HELL: vestigial copy;
    /// STGR/Sidewinder: the fire-and-forget own link). -1 = no lock.
    pub own_target: i64,
    /// Launcher object arena index - the owner link used for impact
    /// protection and HELL post-launch target tracking.
    pub owner: i64,
    /// Guidance-maintained current octagonal slant range (`DAT_00474d80`).
    /// Spawn initializes it to the original launch solution; guidance
    /// solution ticks overwrite it until the missile dies or guidance loses
    /// its target. It is not a preserved initial-range field.
    pub guidance_range: i64,
    /// Half initial launch range (`DAT_00484d80`) - the loft-tier selector,
    /// terminal-phase trigger baseline, and half of the HUD bar denominator.
    /// Doubling it intentionally discards the launch solution's low bit.
    pub half_range: i64,
    /// Loft bias (`DAT_00486d80`) - cancelled to zero on terminal entry,
    /// which is also the one-time horizontal-velocity-zeroing witness.
    pub loft_bias: i64,
    /// Commanded attitudes in oracle angle units, positive pitch nose-up.
    pub desired_pitch: i32,
    pub desired_yaw: u32,
    /// Sidewinder guidance law select: class-6 spawns share the Hellfire
    /// visual template and loft machinery but use their own target link.
    pub sidewinder: bool,
    /// Beam-riding manual ATGM select. Beam riders retain the Hellfire
    /// visual/damage class but reject every target-link guidance path in
    /// favor of continuous pursuit of the launcher's current beam.
    pub beam_rider: bool,
}

/// +4° in oracle degree quanta, positive nose-up - the guided-missile
/// pitch bias `004a846d` adds to the launcher pitch lane when writing the
/// missile's attitude and desired-pitch channels. Object attitude and
/// guidance state share that convention directly.
pub(super) const GUIDED_SPAWN_PITCH_BIAS: u32 = cg_mission::oracle_angle_degrees(4);

/// Ring radii probed around a blocked multiplayer spawn marker, nearest
/// first. Four terrain cells are about 24 ft - enough to clear a pair of
/// Comanche coarse radii - and the widest ring stays inside a typical FARP
/// apron.
const MP_SPAWN_RING_RADII: [i64; 4] = [
    4 * crate::flight::CELL_UNITS as i64,
    8 * crate::flight::CELL_UNITS as i64,
    16 * crate::flight::CELL_UNITS as i64,
    2 * crate::flight::CELL_UNITS as i64,
];

/// Octagonal direction order for the spawn-deconfliction rings. The
/// starting direction rotates with the player slot so simultaneous
/// respawns on one marker peel off in different directions while every
/// peer computes the identical pose.
const MP_SPAWN_RING_DIRS: [(i64, i64); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

impl Sim {
    /// Shared guided-missile spawn `004a846d` (guided-weapons-spec §1):
    /// the missile copies the precomputed hardpoint position into its world
    /// position, inherits launcher velocity plus a small forward impulse,
    /// copies the launcher's current target lock, pitches exactly +4° above
    /// the launcher attitude in the oracle's positive-up angle convention,
    /// and computes the initial octagonal range that selects the loft-bias
    /// tier. Class 2 Stingers spawn the STGR tick; classes 3/6 spawn the
    /// Hellfire visual class - Sidewinders carry the own-link fire-and-forget
    /// guidance differences in their state.
    pub(super) fn guided_spawn(
        player: &crate::object::Object,
        spawn_position: (i64, i64, i64),
        weapon_class: WeaponSlot,
        lock_index: i64,
        owner_index: i64,
        beam_rider: bool,
        snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) -> (crate::object::Object, MissileState) {
        let launch_pitch = if beam_rider {
            player.pitch.wrapping_add(player.dynamics.beam_pitch_offset as u32)
        } else {
            player.pitch.wrapping_add(GUIDED_SPAWN_PITCH_BIAS)
        };
        let launch_yaw = if beam_rider {
            player.yaw.wrapping_add(player.dynamics.beam_yaw_offset as u32)
        } else {
            player.yaw
        };
        let commanded_pitch = launch_pitch as i32;
        // Forward impulse of -0x355 along the longitudinal body axis,
        // rotated through the freshly written missile attitude - biased
        // launcher pitch (eax still holds launcher pitch + 0x2d82d80 at
        // the 00425a60 call), zero roll, launcher yaw - by the oracle's
        // 00425a60/004258d5 interpolated-trig rotate pair. Physical
        // forward is negative longitudinal.
        let (impulse_x, impulse_z, impulse_y) = cg_mission::rotate_roll_pitch_yaw(
            0,
            -853,
            0,
            cg_mission::TransformEntry {
                pitch: launch_pitch,
                roll: 0,
                yaw: launch_yaw,
            },
        );
        let velocity_x = player.vx + i64::from(impulse_x);
        let velocity_z = player.vz + i64::from(impulse_z);
        let velocity_y = player.vy + i64::from(impulse_y);
        // Initial range: octagonal horizontal distance to the locked target
        // plus the missile−launcher vertical term (≈0 at spawn). With no
        // lock the oracle reads garbage through slot −1 - here the range is
        // zero and guidance simply never engages (link −1).
        let target_entry = if lock_index >= 0 {
            snapshot
                .iter()
                .find(|&&(target_slot, ..)| target_slot as i64 == lock_index)
                .copied()
        } else {
            None
        };
        let (initial_range, half_range) = if beam_rider {
            (0, 0)
        } else if let Some((_, target_x, target_z, _, _, _)) =
            target_entry
        {
            // Oracle 004a8594..004a85f0: horizontal terms are the missile's
            // copied hardpoint position minus target; the vertical term is
            // missile altitude minus launcher altitude. With nonzero rail
            // displacement that vertical term does not vanish.
            let delta_x = i64::from(position_delta32(spawn_position.0, target_x));
            let delta_z = i64::from(position_delta32(spawn_position.1, target_z));
            let horizontal_distance = octagonal_hdist(delta_x, delta_z);
            let distance = horizontal_distance
                + pseudoabs(i64::from(position_delta32(spawn_position.2, player.alt)));
            (distance, distance >> 1)
        } else {
            (0, 0)
        };
        // Loft-bias tiers: ≈40°, halved at half-range ≤ ≈265.1 wu, halved
        // again at ≤ ≈133.3 wu.
        let mut loft_bias = if beam_rider {
            0
        } else {
            i64::from(cg_mission::oracle_angle_degrees(40))
        };
        if !beam_rider {
            if half_range <= cg_mission::position_units_for_feet(200) {
                loft_bias = i64::from(cg_mission::oracle_angle_degrees(20));
            }
            if half_range <= cg_mission::position_units_for_feet(100) {
                loft_bias >>= 1;
            }
        }
        let behavior = if weapon_class == WeaponSlot::Stingers {
            crate::object::Behavior::Stinger
        } else {
            crate::object::Behavior::Hellfire
        };
        // Missile body radius/payload: the generic missile spawn overrides
        // the radius with 0xffffc (12 ft). HELLFIRE's extracted template
        // hitpoints are 100, and this same hitpoint field is the direct-hit
        // damage payload. The Stinger template row is not yet extracted;
        // retain its prototype magnitude.
        let hull = match weapon_class {
            WeaponSlot::Hellfires | WeaponSlot::Sidewinders => 100,
            _ => 15,
        };
        let projectile = crate::object::Object {
            generation: 0,
            alive: true,
            behavior,
            unit: None,
            x: spawn_position.0,
            z: spawn_position.1,
            alt: spawn_position.2,
            // Constructor 004a846d copies the missile template's +0xAD
            // flags byte verbatim: 0x05 = active instance + neighbor-scan
            // candidate (c1m4 capture: the hp=51 guided spawn carries
            // 0x05). The 0x10 air-goal bit is a victim-side template flag,
            // not an ordnance spawn bit.
            flags: object_flags::VALID | object_flags::ORDNANCE,
            damage: 0,
            hull,
            age: 0,
            vx: velocity_x,
            vz: velocity_z,
            vy: velocity_y,
            pitch: launch_pitch,
            yaw: launch_yaw,
            roll: 0,
            rotor: 0,
            blast_radius: 0,
            dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
        };
        let missile_guidance = MissileState {
            own_target: if beam_rider { -1 } else { lock_index },
            owner: owner_index,
            guidance_range: initial_range,
            half_range,
            loft_bias,
            desired_pitch: commanded_pitch,
            desired_yaw: launch_yaw,
            sidewinder: weapon_class == WeaponSlot::Sidewinders,
            beam_rider,
        };
        (projectile, missile_guidance)
    }

    /// Whether a candidate multiplayer spawn pose overlaps any collidable
    /// world object under the same cylinder test the caseD contact scan
    /// uses. `subject_index` is excluded so the respawning airframe never
    /// blocks its own pose; pass `u32::MAX` before the object exists.
    fn mp_spawn_pose_clear(
        &self,
        subject: CollisionProfile,
        subject_index: u32,
        x: i64,
        z: i64,
        alt: i64,
    ) -> bool {
        for (candidate_index, candidate) in self.objects.iter_indexed() {
            if candidate_index == subject_index || !candidate.alive || !candidate.is_collidable() {
                continue;
            }
            if !matches!(
                candidate.behavior,
                crate::object::Behavior::Structure
                    | crate::object::Behavior::Vehicle
                    | crate::object::Behavior::Helicopter
                    | crate::object::Behavior::FixedWing
            ) {
                continue;
            }
            let candidate_profile = self.collision_profile_at(candidate_index, candidate);
            let delta_x = i64::from(position_delta32(x, candidate.x));
            let delta_z = i64::from(position_delta32(z, candidate.z));
            let delta_y = i64::from(position_delta32(alt, candidate.alt));
            if collision_cylinder_hit(delta_x, delta_z, delta_y, subject, candidate_profile, true)
                .is_some()
            {
                return false;
            }
        }
        true
    }

    /// Multiplayer spawn deconfliction. The oracle STARTPOS marker pose is
    /// kept verbatim when it overlaps nothing; otherwise a deterministic
    /// ring search returns the nearest offset pose that clears every
    /// collidable object, so a respawning or late-joining airframe never
    /// lands on a parked player, a wreck, or mission hardware. The ring
    /// order rotates with the player slot and every peer evaluates the
    /// same object arena, so all peers derive the identical pose.
    /// When every ring position is blocked the marker pose is returned
    /// unchanged rather than spawning the airframe off the map.
    pub fn mp_spawn_pose(
        &self,
        subject: CollisionProfile,
        subject_index: u32,
        point: MpRespawnPoint,
        player_slot: usize,
    ) -> MpRespawnPoint {
        if self.mp_spawn_pose_clear(subject, subject_index, point.x, point.z, point.alt) {
            return point;
        }
        // Re-seat altitude on each candidate's own terrain so a nudged
        // spawn keeps the deployed-gear contact offset the marker pose
        // carries. Without a terrain probe the marker altitude stands.
        let gear_height = point.alt - self.terrain_height_at(point.x, point.z).unwrap_or(point.alt);
        let start_direction = player_slot % MP_SPAWN_RING_DIRS.len();
        for &radius in &MP_SPAWN_RING_RADII {
            for direction_step in 0..MP_SPAWN_RING_DIRS.len() {
                let (dir_x, dir_z) = MP_SPAWN_RING_DIRS
                    [(start_direction + direction_step) % MP_SPAWN_RING_DIRS.len()];
                let candidate_x = point.x + dir_x * radius;
                let candidate_z = point.z + dir_z * radius;
                let candidate_alt = self
                    .terrain_height_at(candidate_x, candidate_z)
                    .map(|terrain| terrain + gear_height)
                    .unwrap_or(point.alt);
                if self.mp_spawn_pose_clear(
                    subject,
                    subject_index,
                    candidate_x,
                    candidate_z,
                    candidate_alt,
                ) {
                    return MpRespawnPoint {
                        x: candidate_x,
                        z: candidate_z,
                        alt: candidate_alt,
                        ..point
                    };
                }
            }
        }
        point
    }
}
