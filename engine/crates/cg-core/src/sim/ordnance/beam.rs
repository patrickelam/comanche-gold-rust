use super::*;
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    position_units_for_feet as feet,
};

/// Half-angle of the outer direct-lock magnetism aperture measured from the
/// raw airframe boresight. Inside this zone the beam receives only a weak
/// fractional pull toward the target: the pipper visibly leans in as a
/// pre-lock cue, but the player still owns almost all of the correction.
pub const BEAM_MAGNETISM_CONE: i32 = degree_fraction(5, 1);
/// Half-angle of the inner snap aperture measured from the raw airframe
/// boresight. Inside this zone the designator sits exactly on the locked
/// target - the full snap - until the player turns the boresight back out
/// of the aperture or the lock drops.
pub const BEAM_SNAP_CONE: i32 = degree_fraction(3, 1);
/// Weak magnetism divisor applied to the angular error in the outer zone
/// between the snap cone and the magnetism cone.
pub(in crate::sim) const BEAM_MAGNETISM_DIVISOR: i32 = 4;
/// Proportional band and saturated slew rate of the virtual beam-designator
/// positional servos.
pub(in crate::sim) const BEAM_SERVO_BAND: i32 = degree_fraction(1, 2);
pub(in crate::sim) const BEAM_SERVO_SLEW: i32 = degree_fraction(1, 5);
/// Missile steering authority: proportional band and saturated correction
/// applied on the Hellfire behavior's even-tick guidance cadence.
pub(in crate::sim) const BEAM_STEER_BAND: i32 = degree_fraction(3, 2);
pub(in crate::sim) const BEAM_STEER_SLEW: i32 = degree_fraction(1, 2);
/// Beam solution look-ahead along the launcher beam. The missile steers at a
/// point ahead of itself rather than merely copying launcher attitude, so
/// lateral displacement back onto the beam is corrected as well as direction.
pub(in crate::sim) const BEAM_LOOKAHEAD: i64 = feet(400);
/// Continuous motor thrust for beam-riding rounds. This is 125% of the
/// stock Hellfire motor, making the manual weapon fast and comparatively
/// flat while retaining the same drag model.
pub(in crate::sim) const BEAM_RIDER_THRUST: i32 = 38_400;

/// Octagonal angular magnitude used by the snap aperture. This matches the
/// engine's cheap distance metric and produces a regular octagonal cone in
/// yaw/pitch error space.
pub(in crate::sim) fn octagonal_angle_magnitude(yaw_error: i32, pitch_error: i32) -> i32 {
    let yaw = yaw_error.wrapping_abs();
    let pitch = pitch_error.wrapping_abs();
    yaw.max(pitch) + 5 * (yaw.min(pitch) >> 4)
}

/// Two-tier direct-lock beam magnetism. The returned offsets are relative to
/// the raw airframe attitude in `(pitch, yaw, snapped)` order. Inside the
/// outer magnetism cone the offsets are a fraction of the residual angular
/// error - a weak lean-in cue. Inside the inner snap cone the offsets are
/// the full error, so the beam sits exactly on the target while the player
/// keeps the boresight inside the aperture. Either way the missile owns the
/// beam rather than the target object. `target_alt` must already be the
/// target vertical centre.
#[allow(clippy::too_many_arguments)]
pub(in crate::sim) fn beam_magnetism_solution(
    player_x: i64,
    player_z: i64,
    player_alt: i64,
    player_pitch: u32,
    player_yaw: u32,
    target_x: i64,
    target_z: i64,
    target_alt: i64,
) -> Option<(i32, i32, bool)> {
    let delta_x = i64::from(position_delta32(target_x, player_x));
    let delta_z = i64::from(position_delta32(target_z, player_z));
    let horizontal_distance = octagonal_hdist(delta_x, delta_z);
    let target_bearing = bearing32(delta_x, delta_z);
    let yaw_error = target_bearing.wrapping_sub(player_yaw) as i32;
    let altitude_delta = i64::from(position_delta32(target_alt, player_alt));
    let (target_elevation, _) = elevation32(altitude_delta, horizontal_distance);
    let pitch_error = target_elevation.wrapping_sub(player_pitch as i32);
    let magnitude = octagonal_angle_magnitude(yaw_error, pitch_error);
    if magnitude <= BEAM_SNAP_CONE {
        Some((pitch_error, yaw_error, true))
    } else if magnitude <= BEAM_MAGNETISM_CONE {
        Some((
            pitch_error / BEAM_MAGNETISM_DIVISOR,
            yaw_error / BEAM_MAGNETISM_DIVISOR,
            false,
        ))
    } else {
        None
    }
}

/// Live launcher state consumed by a beam-riding missile. The missile does
/// not read the launcher's target link; only its current attitude and virtual
/// designator servos matter.
#[derive(Debug, Clone, Copy)]
pub(in crate::sim) struct BeamLauncherState {
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub pitch: u32,
    pub yaw: u32,
    pub beam_pitch_offset: i32,
    pub beam_yaw_offset: i32,
}

impl BeamLauncherState {
    pub fn beam_pitch(self) -> u32 {
        self.pitch.wrapping_add(self.beam_pitch_offset as u32)
    }

    pub fn beam_yaw(self) -> u32 {
        self.yaw.wrapping_add(self.beam_yaw_offset as u32)
    }
}

/// Solve the beam-riding command for one missile against the launcher's
/// current beam. The beam is represented by a normalized direction vector
/// scaled by 2^16. Projecting the missile displacement onto that vector gives
/// the along-beam distance in object units; the aim point is that distance
/// plus a fixed look-ahead ahead of the launcher. The result is ordinary
/// pursuit of the beam point in `(pitch, yaw)` command order.
pub(in crate::sim) fn beam_guidance_solution(
    object_x: i64,
    object_z: i64,
    object_alt: i64,
    launcher: BeamLauncherState,
) -> (i32, u32) {
    let (beam_x, beam_z, beam_y) = cg_mission::rotate_roll_pitch_yaw(
        0,
        -(1 << 16),
        0,
        cg_mission::TransformEntry {
            pitch: launcher.beam_pitch(),
            roll: 0,
            yaw: launcher.beam_yaw(),
        },
    );
    let rel_x = i64::from(position_delta32(object_x, launcher.x));
    let rel_z = i64::from(position_delta32(object_z, launcher.z));
    let rel_alt = i64::from(position_delta32(object_alt, launcher.alt));
    let along_beam = (rel_x * i64::from(beam_x)
        + rel_z * i64::from(beam_z)
        + rel_alt * i64::from(beam_y))
        >> 16;
    // A missile thrown behind the launcher still receives a finite point in
    // front of it instead of a singular or negative-distance command.
    let aim_distance = (along_beam + BEAM_LOOKAHEAD).max(BEAM_LOOKAHEAD / 2);
    let aim_x = wrapped_position_add(
        launcher.x,
        (aim_distance * i64::from(beam_x)) >> 16,
    );
    let aim_z = wrapped_position_add(
        launcher.z,
        (aim_distance * i64::from(beam_z)) >> 16,
    );
    let aim_alt = wrapped_position_add(
        launcher.alt,
        (aim_distance * i64::from(beam_y)) >> 16,
    );
    let delta_x = i64::from(position_delta32(aim_x, object_x));
    let delta_z = i64::from(position_delta32(aim_z, object_z));
    let desired_yaw = bearing32(delta_x, delta_z);
    let altitude_delta = i64::from(position_delta32(aim_alt, object_alt));
    let horizontal_distance = octagonal_hdist(delta_x, delta_z);
    let (desired_pitch, _) = elevation32(altitude_delta, horizontal_distance);
    (desired_pitch, desired_yaw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cg_mission::oracle_angle_degrees_signed as degrees;

    fn launcher() -> BeamLauncherState {
        BeamLauncherState {
            x: 0,
            z: 0,
            alt: feet(100),
            pitch: 0,
            yaw: 0,
            beam_pitch_offset: 0,
            beam_yaw_offset: 0,
        }
    }

    #[test]
    fn direct_lock_on_boresight_has_no_magnetism_correction() {
        assert_eq!(
            beam_magnetism_solution(0, 0, feet(100), 0, 0, 0, -feet(1000), feet(100)),
            Some((0, 0, true))
        );
    }

    #[test]
    fn magnetism_apertures_are_tiered_and_octagonal() {
        let one_degree = degrees(1);
        let target_at = |angle_degrees: f64| {
            -((angle_degrees.to_radians()).tan() * feet(1000) as f64) as i64
        };
        let solution = beam_magnetism_solution(
            0,
            0,
            feet(100),
            0,
            0,
            target_at(1.0),
            -feet(1000),
            feet(100),
        )
        .expect("one degree off boresight is inside the snap cone");
        assert_eq!(solution.0, 0);
        assert_ne!(solution.1, 0);
        assert!(solution.2, "inside the snap cone the correction is the full error");
        let full_error = bearing32(
            i64::from(position_delta32(target_at(1.0), 0)),
            i64::from(position_delta32(-feet(1000), 0)),
        ) as i32;
        assert_eq!(
            solution.1, full_error,
            "snap correction is exactly the residual angular error, no divisor"
        );
        let outer = beam_magnetism_solution(
            0,
            0,
            feet(100),
            0,
            0,
            target_at(4.0),
            -feet(1000),
            feet(100),
        )
        .expect("four degrees off boresight is inside the outer magnetism cone");
        assert!(!outer.2, "outer zone only leans in weakly");
        let outer_error = bearing32(
            i64::from(position_delta32(target_at(4.0), 0)),
            i64::from(position_delta32(-feet(1000), 0)),
        ) as i32;
        assert_eq!(
            outer.1,
            outer_error / BEAM_MAGNETISM_DIVISOR,
            "outer zone applies the weak divisor to the same residual error"
        );
        assert!(outer.1.abs() <= 4 * one_degree / BEAM_MAGNETISM_DIVISOR + 1);
        assert_eq!(
            beam_magnetism_solution(0, 0, feet(100), 0, 0, target_at(6.0), -feet(1000), feet(100)),
            None,
            "six degrees off boresight is outside both apertures"
        );
        assert!(octagonal_angle_magnitude(degrees(1), degrees(1)) <= BEAM_SNAP_CONE);
        assert!(octagonal_angle_magnitude(degrees(2), degrees(2)) <= BEAM_SNAP_CONE);
        assert!(octagonal_angle_magnitude(degrees(3), degrees(3)) > BEAM_SNAP_CONE);
        assert!(octagonal_angle_magnitude(0, BEAM_SNAP_CONE) <= BEAM_SNAP_CONE);
        assert!(octagonal_angle_magnitude(degrees(3), degrees(3)) <= BEAM_MAGNETISM_CONE);
        assert!(octagonal_angle_magnitude(degrees(4), degrees(4)) > BEAM_MAGNETISM_CONE);
    }

    #[test]
    fn beam_solution_keeps_centered_missile_flying_straight() {
        let (pitch, yaw) = beam_guidance_solution(0, -feet(100), feet(100), launcher());
        assert_eq!(pitch, 0);
        assert_eq!(yaw, 0);
    }

    #[test]
    fn beam_solution_commands_upward_correction_from_below_beam() {
        let (pitch, yaw) = beam_guidance_solution(0, -feet(100), feet(90), launcher());
        assert!(pitch > 0, "below-beam missile receives positive nose-up command");
        assert_eq!(yaw, 0);
    }
}
