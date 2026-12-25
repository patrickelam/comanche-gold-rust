//! Geometry helpers for player weapon attachment points.
//!
//! These helpers preserve the oracle's distinction between render-transform
//! interpolation and direct spawn-time table lookup. They are kept separate
//! from the simulation root because they are coordinate/attachment geometry,
//! not object lifecycle or weapon cadence.

use super::PLAYER_OBJECT_SCALE;
use cg_mission::Theater;

/// Internal rail attachment lookup for the active vehicle profile. The
/// profile carries green-theater 3DO attachment triples per station;
/// `index` is the mod-count launch counter, clamped into the
/// four-station table.
pub(super) fn internal_ordnance_attachment(
    vehicle: &crate::vehicle::VehicleProfile,
    index: usize,
    theater: Theater,
) -> [i32; 3] {
    theater_ordnance_attachment(vehicle.ordnance_attachments[index.min(3)], theater)
}

pub(super) fn efams_ordnance_attachment(
    vehicle: &crate::vehicle::VehicleProfile,
    index: usize,
    theater: Theater,
) -> [i32; 3] {
    theater_ordnance_attachment(vehicle.efams_attachments[index.min(1)], theater)
}

/// Apply the oracle's theater-variant attachment depth: PLAYER.AI's
/// desert/snow body tables carry the rail vertical one unit below the
/// green table (-498023 vs -498022, verified against cmbh/cmch_bod.3do),
/// so the oracle's hardcoded depth table is just the per-theater 3DO data.
/// The decrement is a theater-authoring quantization artifact; it is
/// sub-world-unit noise for airframes whose variants do not vary.
fn theater_ordnance_attachment(station: [i32; 3], theater: Theater) -> [i32; 3] {
    let depth = match theater {
        Theater::Green => station[2],
        Theater::Desert | Theater::Snow => station[2] - 1,
    };
    [station[0], station[1], depth]
}

/// Non-interpolated sine-table access for the spawn-time hardpoint helper.
/// The oracle's cosine view is entry+128 modulo the 512-entry angular period
/// (`004531b0`/`004533b0`).
#[inline]
fn spawn_sin(angle: u32) -> i32 {
    crate::trig_table::oracle_sin(angle)
}

#[inline]
fn spawn_cos(angle: u32) -> i32 {
    crate::trig_table::oracle_cos(angle)
}

/// Oracle spawn-time vector rotation `00428b71`: direct 512-entry trig
/// lookups (`angle >> 0x17`, no interpolation) feeding the same
/// roll-then-pitch-then-yaw sign structure as `004258d5`. This differs
/// deliberately from the render transform stack's bilinearly interpolated
/// trig values, not from its axis order.
fn spawn_rotate_roll_pitch_yaw(
    x: i32,
    z: i32,
    y: i32,
    pitch: u32,
    roll: u32,
    yaw: u32,
) -> (i32, i32, i32) {
    let trig = cg_mission::RotationTrig {
        roll_cos: spawn_cos(roll),
        roll_sin: spawn_sin(roll),
        pitch_cos: spawn_cos(pitch),
        pitch_sin: spawn_sin(pitch),
        yaw_cos: spawn_cos(yaw),
        yaw_sin: spawn_sin(yaw),
    };
    let rotated = cg_mission::forward_rotate_vector([x, z, y], trig);
    (rotated[0], rotated[1], rotated[2])
}

/// Scale and rotate an internal/EFAMS hardpoint with the exact spawn-time
/// helper. Returns `(x, z, altitude)` displacement in object world units.
pub(super) fn body_hardpoint_displacement(
    attachment: [i32; 3],
    pitch: u32,
    roll: u32,
    yaw: u32,
) -> (i32, i32, i32) {
    spawn_mount_displacement(attachment, PLAYER_OBJECT_SCALE, pitch, roll, yaw)
}

/// Scale-parameterized variant of `00428b71` for NPC airframes: the oracle
/// reads the launcher's own scale lane `DAT_00447ae0` (0x15555 for all
/// observed aircraft) rather than the player constant.
pub(super) fn spawn_mount_displacement(
    attachment: [i32; 3],
    uniform_scale: i32,
    pitch: u32,
    roll: u32,
    yaw: u32,
) -> (i32, i32, i32) {
    let x = cg_mission::scale_attachment_component(attachment[0], uniform_scale);
    let z = cg_mission::scale_attachment_component(attachment[1], uniform_scale);
    let y = cg_mission::scale_attachment_component(attachment[2], uniform_scale);
    spawn_rotate_roll_pitch_yaw(x, z, y, pitch, roll, yaw)
}

/// Cannon mount world position. The aa190/aa1b8/aa1e0 writer at
/// `004aae2c..004aaea0` explicitly seeds the render transform stack with a
/// count of one and rotates BODY attachment 0x0c by airframe attitude only;
/// gun azimuth/elevation articulate projectile attitude in the constructor,
/// not this cached spawn point. The helper is render-trig interpolated,
/// unlike the direct-table hardpoint helper below.
pub(super) fn gun_mount_position(
    player: &crate::object::Object,
    vehicle: &crate::vehicle::VehicleProfile,
) -> (i64, i64, i64) {
    let stack = [cg_mission::TransformEntry {
        pitch: player.pitch as u32,
        roll: player.roll as u32,
        yaw: player.yaw as u32,
    }];
    let (x, z, y) = cg_mission::attachment_displacement(
        vehicle.gun_mount_attachment,
        PLAYER_OBJECT_SCALE,
        &stack,
        stack.len(),
    );
    (
        player.x + x as i64,
        player.z + z as i64,
        player.alt + y as i64,
    )
}

/// Internal ordnance/EFAMS hardpoint world position. Oracle helper
/// `00428b71` is invoked only after the rail-open/EFAMS gate accepts, so the
/// launch position depends on airframe attitude - never on stores-rail
/// articulation.
pub(super) fn ordnance_hardpoint_position(
    player: &crate::object::Object,
    attachment: [i32; 3],
) -> (i64, i64, i64) {
    let (x, z, y) = body_hardpoint_displacement(
        attachment,
        player.pitch as u32,
        player.roll as u32,
        player.yaw as u32,
    );
    (
        player.x + x as i64,
        player.z + z as i64,
        player.alt + y as i64,
    )
}
