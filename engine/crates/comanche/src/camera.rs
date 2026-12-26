//! Oracle camera/view-mode state machine.
//!
//! Behavioral source: `docs/specs/camera-system-spec.md`. Mode numbers,
//! the 24-entry table metadata, optical-zoom scalar, smoothing constants,
//! chase pullback/terrain clearance, and the missile-link validity rule are
//! oracle-derived. Renderer presentation remains approximate because this
//! prototype still represents pitch through horizon displacement and roll
//! through a post-render rotation.

use cg_render::{voxel_cos as cos32, voxel_sin as sin32};
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    oracle_angle_degrees_signed as degrees,
    oracle_angle_degree_fraction,
    oracle_angle_degrees,
    oracle_angle_turn_fraction as turn_fraction,
    position_units_for_feet as feet,
};

/// Number of valid oracle camera modes (`0..=23`).
pub const MODE_COUNT: u8 = 24;

pub const MODE_FORWARD_COCKPIT: u8 = 0;
pub const MODE_FULL_SCREEN: u8 = 1;
pub const MODE_LEFT_COCKPIT: u8 = 2;
pub const MODE_RIGHT_COCKPIT: u8 = 3;
pub const MODE_FLYBY: u8 = 4;
pub const MODE_CHASE: u8 = 5;
pub const MODE_LEFT_MFD: u8 = 6;
pub const MODE_RIGHT_MFD: u8 = 7;
pub const MODE_ENEMY: u8 = 8;
pub const MODE_YOUR_VIEW_OF_ENEMY: u8 = 9;
pub const MODE_TEAM_MATE: u8 = 10;
pub const MODE_EXTERNAL_TEAM_MATE: u8 = 11;
pub const MODE_SPIN: u8 = 12;
pub const MODE_LETTERBOX: u8 = 13;
pub const MODE_FULL_LEFT: u8 = 14;
pub const MODE_FULL_RIGHT: u8 = 15;
pub const MODE_DROP: u8 = 16;
pub const MODE_EXTERNAL_FRONT: u8 = 17;
pub const MODE_REAR_THREE_QUARTER: u8 = 18;
pub const MODE_FRONT_THREE_QUARTER: u8 = 19;
pub const MODE_MISSILE: u8 = 21;
pub const MODE_VR_TRACKING: u8 = 23;

/// Byte-decoded row of the oracle mode table at 0x4b438c.
pub struct ModeRow {
    #[allow(dead_code)]
    pub handler: u32,
    pub aux4: u8,
    pub aux5: u8,
    pub aux6: u8,
    #[allow(dead_code)]
    pub name: &'static str,
}

/// The complete byte-extracted table metadata. aux7 is zero in every row.
/// Handler values are retained as provenance even though Rust dispatch is
/// semantic rather than pointer-based.
pub const MODE_TABLE: [ModeRow; MODE_COUNT as usize] = [
    ModeRow {
        handler: 0x004b5441,
        aux4: 0,
        aux5: 1,
        aux6: 1,
        name: "F1 Forward Cockpit",
    },
    ModeRow {
        handler: 0x004b4b56,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "F2 Full Screen",
    },
    ModeRow {
        handler: 0x004b5281,
        aux4: 0,
        aux5: 1,
        aux6: 1,
        name: "F3 Left Cockpit",
    },
    ModeRow {
        handler: 0x004b5361,
        aux4: 0,
        aux5: 1,
        aux6: 1,
        name: "F4 Right Cockpit",
    },
    ModeRow {
        handler: 0x004b68e8,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "F5 Fly-by CAM",
    },
    ModeRow {
        handler: 0x004b5602,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "F6 External Chase",
    },
    ModeRow {
        handler: 0x004b475b,
        aux4: 0,
        aux5: 1,
        aux6: 0,
        name: "F7 Left MFD Close-up",
    },
    ModeRow {
        handler: 0x004b46f5,
        aux4: 0,
        aux5: 1,
        aux6: 0,
        name: "F8 Right MFD Close-up",
    },
    ModeRow {
        handler: 0x004b58f9,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "F9 Enemy View",
    },
    ModeRow {
        handler: 0x004b6aa0,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "F10 Your View of Enemy",
    },
    ModeRow {
        handler: 0x004b6c81,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "F11 Team Mate View",
    },
    ModeRow {
        handler: 0x004b6cc9,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "F12 External Team Mate",
    },
    ModeRow {
        handler: 0x004b6d00,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "Alt+F1 Spin Cam",
    },
    ModeRow {
        handler: 0x004b4960,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "Alt+F2 Letterbox",
    },
    ModeRow {
        handler: 0x004b4a7c,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "Alt+F3 Full Screen Left",
    },
    ModeRow {
        handler: 0x004b4ac8,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "Alt+F4 Full Screen Right",
    },
    ModeRow {
        handler: 0x004b47c1,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "Alt+F5 Drop CAM",
    },
    ModeRow {
        handler: 0x004b55cd,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "Alt+F6 External Front",
    },
    ModeRow {
        handler: 0x004b5556,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "Alt+F7 Rear 3/4",
    },
    ModeRow {
        handler: 0x004b5593,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "Alt+F8 Front 3/4",
    },
    ModeRow {
        handler: 0x004b58f9,
        aux4: 1,
        aux5: 0,
        aux6: 0,
        name: "Alt+F9 Enemy View",
    },
    ModeRow {
        handler: 0x004b5a94,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "Alt+F10 Missile View",
    },
    ModeRow {
        handler: 0x004b6c81,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "Alt+F11 Team Mate View",
    },
    ModeRow {
        handler: 0x004b4b14,
        aux4: 1,
        aux5: 1,
        aux6: 0,
        name: "Alt+F12 VR Headset Tracking",
    },
];

// Oracle fixed-point constants.
pub const COCKPIT_PITCH_BIAS: i32 = degrees(4);
pub const FREELOOK_YAW_STEP: i32 = degrees(1);
pub const FREELOOK_PITCH_STEP: i32 = degree_fraction(3, 4);
pub const FREELOOK_PITCH_CLAMP: i32 = degrees(35);
pub const FREELOOK_ROLL_CLAMP: i32 = turn_fraction(17, 128) as i32;
pub const CHASE_DISTANCE_SEED: i64 = feet(47);
pub const CHASE_VARIANT_DISTANCE: i64 = feet(52);
pub const CHASE_TERRAIN_CLEARANCE: i64 = feet(6);
pub const ENEMY_TERRAIN_CLEARANCE: i64 = feet(8);
pub const FLYBY_TERRAIN_CLEARANCE: i64 = feet(12);
pub const SPIN_DISTANCE_SEED: i64 = feet(30);
pub const SPIN_DISTANCE_LIMIT: i64 = feet(60);
pub const SPIN_HEIGHT_LIMIT: i64 = feet(30);
pub const SPIN_PITCH_LIMIT: i32 = -degrees(22);
pub const SPIN_YAW_ADVANCE: u32 = oracle_angle_degree_fraction(1, 30);

/// Death/camera cinematic thresholds from FUN_004b4538 (the per-frame
/// sequencer that also owns camera dispatch while DAT_004b3ba0 is nonzero).
/// `iVar2` is the wreck's terrain-probe altitude - object altitude minus the
/// heightfield sample at the object position, the same quantity the mission
/// end flow gates its debrief transition on.
pub const DEATH_CINEMATIC_HIGH_AGL: i64 = feet(60) + 1;
pub const DEATH_CINEMATIC_SPIN_AGL: i64 = feet(10);
pub const DEATH_CINEMATIC_SPIN_MIN_TICKS: u64 = 359;

/// FUN_004b4538 cinematic mode-byte selection. State 1 (dying/crash
/// sequence): wreck at/above `0x4fffed` forces Fly-by CAM (4); a wreck below
/// `0xd5552` more than `0x167` sequence ticks after the hull-death latch
/// forces Spin CAM (0xc) - the same gate that latches the debrief; every
/// other altitude forces Drop CAM (0x10). State 2 (ended) forces Spin CAM
/// unconditionally. The oracle stores the result into DAT_00412641 before
/// dispatching the mode handler, so user F-key input cannot leave the
/// cinematic.
pub fn death_cinematic_mode(wreck_agl: i64, sequence_ticks: u64, ended: bool) -> u8 {
    if ended {
        return MODE_SPIN;
    }
    if wreck_agl >= DEATH_CINEMATIC_HIGH_AGL {
        MODE_FLYBY
    } else if wreck_agl < DEATH_CINEMATIC_SPIN_AGL
        && sequence_ticks > DEATH_CINEMATIC_SPIN_MIN_TICKS
    {
        MODE_SPIN
    } else {
        MODE_DROP
    }
}

/// Default view-cycle list for the non-oracle cycle convenience input: the
/// forward cockpit first, then progressively external presentation views.
/// Users replace the list with `[camera] view_cycle` in comanche.cfg.
pub const DEFAULT_VIEW_CYCLE: [u8; 5] = [
    MODE_FORWARD_COCKPIT,
    MODE_FULL_SCREEN,
    MODE_CHASE,
    MODE_EXTERNAL_FRONT,
    MODE_FLYBY,
];

/// Parse a `[camera] view_cycle` list: comma-separated mode bytes in decimal
/// or `0x` hex. Invalid bytes, duplicates, and empty tokens drop out; `none`
/// alone disables the cycle. Tracked-view rows (enemy/team-mate/missile)
/// remain selectable here - `select_mode` owns their availability rules.
pub fn parse_view_cycle(text: &str) -> Vec<u8> {
    let mut cycle = Vec::new();
    for token in text.split(',') {
        let token = token.trim();
        let parsed = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            .or_else(|| token.parse::<u8>().ok());
        if let Some(mode) = parsed {
            if mode < MODE_COUNT && !cycle.contains(&mode) {
                cycle.push(mode);
            }
        }
    }
    cycle
}

/// Step the view cycle from `current`. When the active mode is in the list
/// the neighbor in the step direction is selected, wrapping at the ends;
/// otherwise forward steps enter at the head of the list and backward steps
/// at the tail. Empty cycles and the empty-direction case produce nothing.
pub fn cycle_mode(cycle: &[u8], current: u8, forward: bool) -> Option<u8> {
    if cycle.is_empty() {
        return None;
    }
    let len = cycle.len();
    match cycle.iter().position(|&mode| mode == current) {
        Some(index) => {
            let next = if forward {
                (index + 1) % len
            } else {
                (index + len - 1) % len
            };
            Some(cycle[next])
        }
        None => Some(if forward { cycle[0] } else { cycle[len - 1] }),
    }
}

pub const ZOOM_INITIAL: u32 = turn_fraction(1, 4);
pub const ZOOM_MIN: u32 = oracle_angle_degrees(60);
pub const ZOOM_MAX: u32 = oracle_angle_degrees(90);
pub const ZOOM_IN_STEP: u32 = oracle_angle_degrees(5);
pub const ZOOM_OUT_STEP: u32 = oracle_angle_degrees(2);
pub const ZOOM_FINE_STEP: u32 = oracle_angle_degree_fraction(1, 2);

/// CMAH_BOD (PLAYER.AI part 0, identical across green/desert/snow theaters)
/// attachment 'A' - the cockpit eye point. Every cockpit-family oracle
/// handler that runs the direct primitive 004b5852 then applies the seat
/// correction when the tracked object's type record is the player type
/// 0x42e204: helper 00425744 with attachment index 0, uniform scale
/// DAT_00424464..70 = 0x15555, and a depth-1 attitude stack holding the
/// raw object pitch/roll/yaw. Confirmed call sites: F1 004b54b0, F2
/// 004b4cba, F3 004b532a, F4 004b540a. Alt+F3/F4 (004b4a7c/004b4ac8),
/// Alt+F12 VR
/// (004b4b14), and F11 team mate (004b6c81 via 004b4b68) all enter the
/// freelook body ahead of the shared correction at 004b4cba. The MFD
/// close-ups 004b475b/004b46f5 and the Alt+F2 letterbox body 004b4960 do
/// not run it.
const COMA_SEAT_ATTACHMENT: [i32; 3] = [-281, -773769, -171965];
const SEAT_ATTACHMENT_SCALE: i32 = 87_381;

/// Byte-exact cockpit seat displacement `(x,z,alt)` for the player
/// object, mirroring helper 00425744 + its caller's add into the camera
/// position globals. `lateral` is the host extension for side-by-side
/// airframes: it shifts the seat attachment's x component before the
/// attitude transform, so zero reproduces the oracle displacement exactly.
fn seat_attachment_displacement(object: &ObjectSnapshot, lateral: i32) -> (i64, i64, i64) {
    let entries = [cg_mission::TransformEntry {
        pitch: object.pitch,
        roll: object.roll,
        yaw: object.yaw,
    }];
    let attachment = [
        COMA_SEAT_ATTACHMENT[0] + lateral,
        COMA_SEAT_ATTACHMENT[1],
        COMA_SEAT_ATTACHMENT[2],
    ];
    let (disp_x, disp_z, disp_y) =
        cg_mission::attachment_displacement(attachment, SEAT_ATTACHMENT_SCALE, &entries, 1);
    (disp_x as i64, disp_z as i64, disp_y as i64)
}

/// Snapshot of the object state consumed by camera handlers. Positions and
/// velocities are raw world units; angles use the oracle full-circle u32.
#[derive(Debug, Clone, Copy)]
pub struct ObjectSnapshot {
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub vx: i64,
    pub vz: i64,
    pub vy: i64,
    pub yaw: u32,
    pub pitch: u32,
    pub roll: u32,
    /// Type-record +0x94 vertical eye/camera offset. Oracle handlers add it
    /// only to the smoothed external-camera state, spin/enemy pullbacks, and
    /// the target inset - never to the raw object copies the cockpit
    /// primitives make.
    pub vertical_offset: i64,
    /// Type/object radius used by enemy-view pullback. Zero when unknown.
    pub radius: i64,
    /// Sim object-table index of the tracked object, feeding the oracle
    /// `DAT_00449af4` plot-exclusion channel. `u32::MAX` when unknown -
    /// the plot loops never carry that slot, so the exclusion is inert.
    pub table_index: u32,
}

impl From<&cg_core::Object> for ObjectSnapshot {
    fn from(object: &cg_core::Object) -> Self {
        ObjectSnapshot {
            x: object.x,
            z: object.z,
            alt: object.alt,
            vx: object.vx,
            vz: object.vz,
            vy: object.vy,
            yaw: object.yaw,
            pitch: object.pitch,
            roll: object.roll,
            vertical_offset: 0,
            radius: 0,
            table_index: u32::MAX,
        }
    }
}

impl ObjectSnapshot {
    /// Chainable geometry fill for the type-record lanes the object model
    /// does not yet carry. `radius` feeds enemy-view pullback distances and
    /// `vertical_offset` is the type-record +0x94 offset the oracle adds to
    /// the smoothed tracking copy and the external/pullback camera bases.
    #[cfg(test)]
    pub fn with_geometry(mut self, radius: i64, vertical_offset: i64) -> Self {
        self.radius = radius;
        self.vertical_offset = vertical_offset;
        self
    }
}

/// A missile-view candidate. `index` is the arena slot used to suppress the
/// projectile's own tracer/model while the camera rides it.
#[derive(Debug, Clone, Copy)]
pub struct MissileSnapshot {
    pub index: u32,
    pub object: ObjectSnapshot,
}

/// Oracle launcher↔projectile reciprocity test for the link array at
/// 0x49ed80: launcher link non-negative, projectile active flag bit 0x01,
/// and projectile back-link exactly the launcher object index.
pub fn reciprocal_link_valid(
    launcher_link: i32,
    missile_flags: u32,
    missile_back_link: i32,
    launcher_index: i32,
) -> bool {
    launcher_link >= 0 && missile_flags & 1 != 0 && missile_back_link == launcher_index
}

/// Byte-decoded ownship exclusion write in `FUN_004b4538`: when a mode row
/// marks interior tracking (`aux5 != 0`), the tracked object is hidden unless
/// its `aux6` byte is set AND detail bit `Y.4`/`DAT_00412644 & 0x10` is set.
/// The object plot loops at `00450bf2`/`00450c70` skip exactly the object
/// index in the resulting `DAT_00449af4` channel.
pub fn tracked_object_excluded(aux5: u8, aux6: u8, see_blades_from_inside: bool) -> bool {
    aux5 != 0 && (aux6 == 0 || !see_blades_from_inside)
}

/// Camera pose and mode-controlled compositing decisions.
#[derive(Debug, Clone, Copy)]
pub struct CameraPose {
    pub x: i64,
    pub z: i64,
    pub alt: i64,
    pub yaw: u32,
    pub pitch: i32,
    pub roll: i32,
    pub hud: bool,
    pub cockpit_panel: bool,
    pub panel_displays: bool,
    pub target_inset: bool,
    pub viewport: ViewportShape,
    /// Ordnance object excluded from rendering in missile view.
    pub hidden_ordnance: Option<u32>,
    /// Tracked object excluded from the object-table plot - the oracle
    /// `DAT_00449af4` channel. Set whenever the camera rides the object
    /// itself (cockpit/inside modes with the see-blades toggle honoring
    /// the +0x32 byte), so the airframe does not render from inside.
    pub hidden_tracked: Option<u32>,
    /// True for modes whose oracle handlers draw the tracked aircraft.
    pub external: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportShape {
    Full,
    Letterbox,
    LeftMfdCloseup,
    RightMfdCloseup,
}

impl CameraPose {
    pub fn direct(object: &ObjectSnapshot) -> Self {
        CameraPose {
            x: cg_core::object::object_position32(object.x),
            z: cg_core::object::object_position32(object.z),
            // Oracle cockpit/direct copies (004b5852, 004b4b56) take the
            // raw object altitude; type +0x94 reaches the camera only
            // through the smoothed external state and explicit pullbacks.
            alt: cg_core::object::object_position32(object.alt),
            yaw: object.yaw,
            pitch: object.pitch as i32,
            roll: object.roll as i32,
            hud: false,
            cockpit_panel: false,
            panel_displays: false,
            target_inset: false,
            viewport: ViewportShape::Full,
            hidden_ordnance: None,
            hidden_tracked: None,
            external: false,
        }
    }
}

const FIXED_CAMERA_MIN_RESEED_DISTANCE: i64 = feet(200);
const FIXED_CAMERA_LEAD_ANGLE_BIAS: u32 = oracle_angle_degrees(60);
const FIXED_CAMERA_LEAD_SIDE_DISTANCE: i32 = feet(80) as i32;

/// The fly-by/drop handlers consume the oracle's 512-entry 2.31 sine table,
/// with cosine at table index +128. Host-side CORDIC is the deterministic
/// 2.30 form of the same fixed-point function, doubled and saturated back
/// into the table's signed 31-bit range.
fn fixed_camera_sin31(index: u32) -> i32 {
    let angle = index.wrapping_shl(23);
    (sin32(angle) * 2).clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

fn imul_high32(left: i32, right: i32) -> i32 {
    ((left as i64 * right as i64) >> 32) as i32
}

/// Oracle register-width magnitude input to the octagonal lead-length
/// approximation: positive values are unchanged while negative values are
/// bitwise-inverted (`abs(value) - 1`).
fn fixed_camera_abs_component(value: i32) -> i64 {
    (value ^ (value >> 31)) as i64
}

fn fixed_camera_octant_magnitude(x: i32, z: i32) -> i64 {
    let abs_x = fixed_camera_abs_component(x);
    let abs_z = fixed_camera_abs_component(z);
    let (larger, smaller) = if abs_x >= abs_z {
        (abs_x, abs_z)
    } else {
        (abs_z, abs_x)
    };
    larger + 5 * (smaller >> 4)
}

/// Distance output of the oracle atan2 helper 00453c63 as consumed by the
/// fixed-camera reseed comparisons. The helper arithmetic-halves both input
/// deltas before the ones-complement magnitude/octant chain and doubles the
/// final result, preserving its shift-first rounding rather than substituting
/// the mathematically cleaner `max + 5*min/16` formula.
fn fixed_camera_reseed_distance(
    anchor_x: i64,
    anchor_z: i64,
    object_x: i64,
    object_z: i64,
) -> i64 {
    let delta_x = (anchor_x as i32).wrapping_sub(object_x as i32) >> 1;
    let delta_z = (anchor_z as i32).wrapping_sub(object_z as i32) >> 1;
    let magnitude = fixed_camera_octant_magnitude(delta_x, delta_z);
    magnitude * 2
}

/// Byte-decoded lead vector shared by Fly-by CAM (004b68e8) and Drop CAM
/// (004b47c1): velocity lookahead in signed-dword lanes plus a rotated
/// high-multiply offset of the 80-foot source constant. The oracle's 2.31
/// high-word multiplication halves that source magnitude, so the resulting
/// horizontal standoff is 40 feet even when the tracked object has no
/// horizontal velocity. Returns x/z lead offsets and the shift-first
/// octagonal lead magnitude used for each mode's reseed threshold.
fn fixed_camera_anchor_lead(
    obj: &ObjectSnapshot,
    lookahead_shift: u32,
) -> (i32, i32, i64) {
    let table_index = obj
        .yaw
        .wrapping_add(FIXED_CAMERA_LEAD_ANGLE_BIAS)
        >> 23;
    let sine = fixed_camera_sin31(table_index);
    let cosine = fixed_camera_sin31((table_index + 128) & 511);
    let side_distance = -FIXED_CAMERA_LEAD_SIDE_DISTANCE;
    let correction_x = imul_high32(side_distance, sine);
    let correction_z = imul_high32(side_distance, cosine);
    let lead_x = (obj.vx as i32)
        .wrapping_shl(lookahead_shift)
        .wrapping_add(correction_x);
    let lead_z = (obj.vz as i32)
        .wrapping_shl(lookahead_shift)
        .wrapping_add(correction_z);
    let magnitude = fixed_camera_octant_magnitude(lead_x, lead_z);
    (lead_x, lead_z, magnitude)
}

/// Stateful oracle camera system. `update_tracking` is the simulation-tick
/// half (004b3bd0); `compute_pose` is the render-dispatch half.
pub struct CameraSystem {
    mode: u8,
    previous_mode: u8,
    initial_mode: u8,
    closeup_return_mode: u8,
    view_changed: bool,
    /// Oracle DAT_00412641 override installed by the death sequencer
    /// (FUN_004b4538). While `Some`, compute_pose rewrites `mode` before
    /// dispatch exactly like the oracle's unconditional store; `None`
    /// returns mode ownership to user input.
    forced_mode: Option<u8>,

    freelook_yaw: i32,
    freelook_pitch: i32,
    freelook_roll: i32,

    zoom_scalar: u32,

    smooth_x: i64,
    smooth_z: i64,
    smooth_alt: i64,
    smooth_yaw: u32,
    smooth_pitch: u32,
    smooth_roll: u32,
    tracking_initialized: bool,

    /// DAT_004b3b44 in the oracle - exponentially smoothed pitch reused by
    /// the panel-slide computation.
    panel_pitch: i32,

    chase_distance: i64,

    spin_yaw: u32,
    spin_pitch: i32,
    spin_distance: i64,
    spin_height: i64,

    flyby_anchor: Option<(i64, i64, i64, i64)>,
    drop_anchor: Option<(i64, i64, i64)>,

    /// Wingman snapshot supplied by the host for the team-mate modes. This
    /// models the oracle `DAT_0042e1cc` wingman object slot that the F11/F12
    /// handlers copy into the tracked-object global `DAT_004a7d8c` before
    /// running the cockpit-freelook (004b4b68) and external-chase (004b560c)
    /// bodies respectively. `None` is the oracle negative case: the handlers
    /// play the unavailable-view beep and keep the current view; the
    /// prototype retains the tracked player object instead of switching.
    teammate: Option<ObjectSnapshot>,

    /// Detail-menu "See Blades from Inside" analogue - oracle menu-variable
    /// bit `Y.4` (`DAT_00412644 & 0x10`). It controls the per-frame object
    /// exclusion channel before mode dispatch.
    pub see_blades_from_inside: bool,

    /// Pilot seat lateral displacement in model-attachment units, added to
    /// the seat attachment's x component before the attitude transform.
    /// Zero reproduces the oracle centerline seat exactly; side-by-side
    /// airframes carry the pilot-in-command offset from their vehicle
    /// profile. Host extension with no oracle analogue - the oracle only
    /// ever flew the centerline Comanche.
    seat_lateral_offset: i32,
}

impl Default for CameraSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl CameraSystem {
    pub fn new() -> Self {
        CameraSystem {
            mode: MODE_FORWARD_COCKPIT,
            previous_mode: MODE_FORWARD_COCKPIT,
            initial_mode: MODE_FORWARD_COCKPIT,
            closeup_return_mode: MODE_FORWARD_COCKPIT,
            view_changed: true,
            forced_mode: None,
            freelook_yaw: 0,
            freelook_pitch: 0,
            freelook_roll: 0,
            zoom_scalar: ZOOM_INITIAL,
            smooth_x: 0,
            smooth_z: 0,
            smooth_alt: 0,
            smooth_yaw: 0,
            smooth_pitch: 0,
            smooth_roll: 0,
            tracking_initialized: false,
            panel_pitch: 0,
            chase_distance: CHASE_DISTANCE_SEED,
            spin_yaw: 0,
            spin_pitch: 0,
            spin_distance: SPIN_DISTANCE_SEED,
            spin_height: 0,
            flyby_anchor: None,
            drop_anchor: None,
            teammate: None,
            see_blades_from_inside: false,
            seat_lateral_offset: 0,
        }
    }

    /// Install the pilot seat lateral displacement for this session's
    /// aircraft, in model-attachment units (positive = right seat). Called
    /// once at session construction from the vehicle profile; zero is the
    /// oracle centerline behavior.
    pub fn set_seat_lateral_offset(&mut self, offset: i32) {
        self.seat_lateral_offset = offset;
    }

    pub fn mode(&self) -> u8 {
        self.mode
    }

    pub fn zoom_scalar(&self) -> u32 {
        self.zoom_scalar
    }

    /// Install or clear the wingman snapshot consumed by the team-mate
    /// modes. Call once per rendered frame before `compute_pose` when the
    /// sim exposes a wingman object; pass `None` when it does not. When a
    /// snapshot is installed and a team-mate mode is active, the host should
    /// also feed `update_tracking` with that snapshot - the oracle's
    /// smoothed tracking copy reads the redirected tracked-object slot
    /// (`DAT_004a7d8c`), which F11/F12 point at the wingman.
    pub fn set_teammate_snapshot(&mut self, teammate: Option<ObjectSnapshot>) {
        self.teammate = teammate;
    }

    /// Whether this mode's oracle handler consumes freelook offsets.
    /// `MODE_TEAM_MATE` enters the shared cockpit-freelook body (004b4b68)
    /// and `MODE_EXTERNAL_TEAM_MATE` enters the external-chase body
    /// (004b560c); both consume the same freelook globals as their base
    /// handlers.
    pub fn uses_freelook(&self) -> bool {
        matches!(
            self.mode,
            MODE_FULL_SCREEN
                | MODE_CHASE
                | MODE_EXTERNAL_FRONT
                | MODE_REAR_THREE_QUARTER
                | MODE_FRONT_THREE_QUARTER
                | MODE_FULL_LEFT
                | MODE_FULL_RIGHT
                | MODE_TEAM_MATE
                | MODE_EXTERNAL_TEAM_MATE
                | MODE_VR_TRACKING
        )
    }

    /// Install or clear the death-sequencer camera override. Pass the byte
    /// from [`death_cinematic_mode`] each frame while the single-player
    /// death sequence runs (oracle DAT_004b3ba0 == 1) or has ended (== 2),
    /// and `None` otherwise. The forced byte is applied inside
    /// `compute_pose`, so it wins over any `select_mode` call in the same
    /// frame - matching the oracle, which rewrites DAT_00412641 after input
    /// handling and before mode dispatch.
    pub fn force_mode(&mut self, mode: Option<u8>) {
        self.forced_mode = mode.filter(|mode_byte| *mode_byte < MODE_COUNT);
    }

    /// Select an oracle mode byte directly. Invalid bytes are ignored.
    pub fn select_mode(&mut self, mode: u8) -> bool {
        if mode >= MODE_COUNT {
            return false;
        }
        // F7/F8 close-ups are toggles: pressing the active close-up key a
        // second time restores the view captured when the close-up opened.
        if matches!(mode, MODE_LEFT_MFD | MODE_RIGHT_MFD) && mode == self.mode {
            self.previous_mode = self.mode;
            self.mode = self.closeup_return_mode;
        } else {
            if matches!(mode, MODE_LEFT_MFD | MODE_RIGHT_MFD)
                && !matches!(self.mode, MODE_LEFT_MFD | MODE_RIGHT_MFD)
            {
                self.closeup_return_mode = self.mode;
            }
            self.previous_mode = self.mode;
            self.mode = mode;
        }
        // The F1 handler reseeds the mission-restart initial-mode byte.
        if self.mode == MODE_FORWARD_COCKPIT {
            self.initial_mode = MODE_FORWARD_COCKPIT;
        }
        self.view_changed = true;
        true
    }

    /// F-key selection: base F1..F12 indexes 0..11, Alt OR Ctrl adds 0x0c.
    #[cfg(test)]
    pub fn select_fkey(&mut self, f_index_zero_based: u8, modified: bool) -> Option<u8> {
        if f_index_zero_based >= 12 {
            return None;
        }
        let mode = f_index_zero_based + if modified { 12 } else { 0 };
        self.select_mode(mode).then_some(mode)
    }

    /// Per-tick optical zoom. `;` uses the oracle's positive step and `'`
    /// the negative step; Right Shift selects the fine step. The decoded
    /// clamp is asymmetric and lies just below the initial scalar at the
    /// positive end, matching the oracle bytes.
    pub fn zoom_tick(&mut self, zoom_in: bool, zoom_out: bool, fine: bool) {
        if zoom_in {
            let step = if fine { ZOOM_FINE_STEP } else { ZOOM_IN_STEP };
            self.zoom_scalar = self.zoom_scalar.saturating_add(step).min(ZOOM_MAX);
        }
        if zoom_out {
            let step = if fine { ZOOM_FINE_STEP } else { ZOOM_OUT_STEP };
            self.zoom_scalar = self.zoom_scalar.saturating_sub(step).max(ZOOM_MIN);
        }
    }

    /// Relative focal scale corresponding to the zoom scalar. At the
    /// default scalar this is exactly 1.0 in 16.16 fixed point.
    /// Oracle byte chain (camera-system-spec, optical zoom): both projection
    /// focal scales are proportional to `cot((scalar >> 1) in full-turn
    /// units)`, so the ratio against the default 45° half-angle is plain
    /// cotangent - the minimum scalar 0x2aaaaa80 (30° half-angle) magnifies
    /// by ~1.732, not the linear 1.5.
    pub fn zoom_focal_scale_q16(&self) -> i64 {
        cg_render::camera::zoom_focal_scale_q16(self.zoom_scalar)
    }

    /// Keyboard freelook dynamics from camera_tracking_update. The exact
    /// physical-direction assignment is unresolved in the oracle decode;
    /// the magnitudes and clamp are byte-decoded.
    pub fn freelook_tick(
        &mut self,
        yaw_left: bool,
        yaw_right: bool,
        pitch_down: bool,
        pitch_up: bool,
        recenter: bool,
    ) {
        if !self.uses_freelook() {
            return;
        }
        if yaw_left {
            self.freelook_yaw = self.freelook_yaw.wrapping_sub(FREELOOK_YAW_STEP);
        }
        if yaw_right {
            self.freelook_yaw = self.freelook_yaw.wrapping_add(FREELOOK_YAW_STEP);
        }
        if pitch_up && self.freelook_pitch < FREELOOK_PITCH_CLAMP {
            self.freelook_pitch = self.freelook_pitch.wrapping_add(FREELOOK_PITCH_STEP);
        }
        if pitch_down && self.freelook_pitch > -FREELOOK_PITCH_CLAMP {
            self.freelook_pitch = self.freelook_pitch.wrapping_sub(FREELOOK_PITCH_STEP);
        }
        if recenter {
            self.freelook_yaw = 0;
            self.freelook_pitch = 0;
            self.freelook_roll = 0;
        }
    }

    /// Simulation-side tracking update. The position target is object
    /// position plus sixteen ticks of velocity lookahead; x/z and angles use
    /// rounded 1/16 exponential smoothing, altitude uses rounded 1/32.
    pub fn update_tracking(&mut self, obj: &ObjectSnapshot) {
        // Spin-cam state advances unconditionally in the oracle tracking
        // update, even though only mode 0x0c consumes it.
        self.spin_yaw = self.spin_yaw.wrapping_sub(SPIN_YAW_ADVANCE);
        if self.spin_pitch > SPIN_PITCH_LIMIT {
            self.spin_pitch -= 64_080;
        }
        if self.spin_distance < SPIN_DISTANCE_LIMIT {
            self.spin_distance += 1_279;
        }
        if self.spin_height < SPIN_HEIGHT_LIMIT {
            self.spin_height += 145;
        }

        self.panel_pitch += (obj.pitch as i32 - self.panel_pitch) >> 5;

        if !self.tracking_initialized {
            self.seed_smoothed(obj);
            self.tracking_initialized = true;
            return;
        }

        self.smooth_yaw = smooth_angle16(self.smooth_yaw, obj.yaw);
        self.smooth_pitch = smooth_angle16(self.smooth_pitch, obj.pitch);
        self.smooth_roll = smooth_angle16(self.smooth_roll, obj.roll);
        // 004b3bd0 evaluates the velocity lookahead, subtraction, rounding
        // add, shift, and smoothed-store update in dword lanes. Preserving
        // the wrap is essential at the signed object-position boundary: the
        // short cross-boundary delta is a few world units, while an i64 host
        // subtraction manufactures a 2^32-unit excursion through every
        // terrain repeat.
        let target_x = cg_core::object::object_position_add(obj.x, obj.vx * 16);
        let target_z = cg_core::object::object_position_add(obj.z, obj.vz * 16);
        let target_alt = cg_core::object::object_position_add(
            cg_core::object::object_position_add(obj.alt, obj.vy * 16),
            obj.vertical_offset,
        );
        self.smooth_x = smooth_position16(self.smooth_x, target_x);
        self.smooth_z = smooth_position16(self.smooth_z, target_z);
        self.smooth_alt = smooth_position32(self.smooth_alt, target_alt);
    }

    fn seed_smoothed(&mut self, obj: &ObjectSnapshot) {
        self.smooth_x = cg_core::object::object_position32(obj.x);
        self.smooth_z = cg_core::object::object_position32(obj.z);
        self.smooth_alt = cg_core::object::object_position_add(obj.alt, obj.vertical_offset);
        self.smooth_yaw = obj.yaw;
        self.smooth_pitch = obj.pitch;
        self.smooth_roll = obj.roll;
    }

    /// Render-side mode dispatch. `terrain_height` is the direct nearest-cell
    /// world-unit height reader, matching the oracle heightfield probe scale.
    pub fn compute_pose(
        &mut self,
        obj: &ObjectSnapshot,
        target: Option<&ObjectSnapshot>,
        missile: Option<MissileSnapshot>,
        terrain_height: impl Fn(i32, i32) -> i32,
    ) -> CameraPose {
        // FUN_004b4538 writes DAT_00412641 before dispatching the mode
        // handler, so the cinematic byte overrides whatever the input half
        // selected this frame. DAT_004b44a8 (the oracle view-changed flag)
        // is set only when the forced byte differs from the previously
        // dispatched one, so cinematic handlers reseed on real transitions
        // rather than every tick.
        if let Some(mode) = self.forced_mode {
            if self.mode != mode {
                self.previous_mode = self.mode;
                self.mode = mode;
                self.view_changed = true;
            }
        }
        let changed = self.view_changed;
        self.view_changed = false;
        let mut pose = match self.mode {
            MODE_FORWARD_COCKPIT => {
                let mut pose = self.cockpit_direct(obj);
                pose.hud = true;
                pose.cockpit_panel = true;
                pose.panel_displays = true;
                pose
            }
            MODE_FULL_SCREEN | MODE_VR_TRACKING => {
                let mut pose = self.cockpit_freelook(obj, changed);
                pose.hud = true;
                pose.target_inset = true;
                pose
            }
            MODE_LEFT_COCKPIT | MODE_RIGHT_COCKPIT => {
                let left = self.mode == MODE_LEFT_COCKPIT;
                let mut pose = self.side_cockpit(obj, left);
                pose.hud = true;
                pose.cockpit_panel = true;
                // Byte decode: the side panels have no live MFD page calls.
                pose.panel_displays = false;
                pose
            }
            MODE_FULL_LEFT | MODE_FULL_RIGHT => {
                let left = self.mode == MODE_FULL_LEFT;
                let mut pose = self.side_cockpit(obj, left);
                pose.cockpit_panel = false;
                pose.panel_displays = false;
                pose.hud = true;
                pose.target_inset = true;
                pose
            }
            MODE_CHASE => {
                if changed {
                    self.freelook_yaw = 0;
                    self.freelook_pitch = 0;
                    self.freelook_roll = 0;
                }
                self.chase_pose(obj, changed, CHASE_DISTANCE_SEED, &terrain_height)
            }
            MODE_EXTERNAL_FRONT | MODE_REAR_THREE_QUARTER | MODE_FRONT_THREE_QUARTER => {
                if changed {
                    self.chase_distance = CHASE_VARIANT_DISTANCE;
                    self.freelook_pitch = match self.mode {
                        MODE_EXTERNAL_FRONT => 0,
                        _ => -cg_mission::oracle_angle_degrees_signed(12),
                    };
                    self.freelook_yaw = match self.mode {
                        MODE_EXTERNAL_FRONT => (1u32 << 31) as i32,
                        MODE_REAR_THREE_QUARTER => -cg_mission::oracle_angle_degrees_signed(22),
                        _ => cg_mission::oracle_angle_degrees_signed(202),
                    };
                }
                self.chase_pose(obj, changed, self.chase_distance, &terrain_height)
            }
            MODE_MISSILE => {
                if let Some(missile) = missile {
                    let mut pose = CameraPose::direct(&missile.object);
                    pose.pitch = missile.object.pitch as i32;
                    pose.roll = missile.object.roll as i32;
                    pose.hidden_ordnance = Some(missile.index);
                    pose
                } else {
                    // Invalid/absent launcher link: the oracle falls through
                    // into the cockpit freelook body while remaining in the
                    // missile mode byte.
                    let mut pose = self.cockpit_freelook(obj, changed);
                    pose.hud = true;
                    pose.target_inset = true;
                    pose
                }
            }
            MODE_SPIN => self.spin_pose(obj, changed, &terrain_height),
            MODE_LETTERBOX => {
                // Letterbox is the verbatim cockpit copy: unusually, even the
                // standard direct-cockpit pitch bias is absent.
                let mut pose = CameraPose::direct(obj);
                pose.viewport = ViewportShape::Letterbox;
                pose
            }
            MODE_LEFT_MFD | MODE_RIGHT_MFD => {
                let mut pose = self.cockpit_direct(obj);
                pose.viewport = if self.mode == MODE_LEFT_MFD {
                    ViewportShape::LeftMfdCloseup
                } else {
                    ViewportShape::RightMfdCloseup
                };
                pose
            }
            MODE_ENEMY => self.enemy_pose(obj, target, &terrain_height),
            MODE_YOUR_VIEW_OF_ENEMY => self.your_enemy_pose(obj, target, &terrain_height),
            MODE_FLYBY => self.flyby_pose(obj, changed, false, &terrain_height),
            MODE_DROP => self.flyby_pose(obj, changed, true, &terrain_height),
            MODE_TEAM_MATE => {
                // Oracle F11 (004b6c81): a nonnegative wingman slot
                // (DAT_0042e1cc) rebinds the tracked object to the wingman,
                // marks its camera flag byte 2, and enters the shared
                // cockpit-freelook body (004b4b68) - including the seat
                // correction - on that object. The negative slot keeps the
                // current view; the prototype retains the player object.
                let mate = self.teammate.unwrap_or(*obj);
                let mut pose = self.cockpit_freelook(&mate, changed);
                pose.hud = true;
                pose.external = self.teammate.is_some();
                pose
            }
            MODE_EXTERNAL_TEAM_MATE => {
                // Oracle F12 (004b6cc9): same DAT_0042e1cc rebind, then the
                // F6 external-chase body at 004b560c on the wingman.
                let mate = self.teammate.unwrap_or(*obj);
                self.chase_pose(&mate, changed, CHASE_DISTANCE_SEED, &terrain_height)
            }
            _ => self.cockpit_direct(obj),
        };
        // Cockpit-family handlers add the player seat attachment to the
        // camera position after the direct primitive seeds it from the
        // object transform (see COMA_SEAT_ATTACHMENT provenance above).
        // cockpit_freelook/cockpit_direct/side_cockpit poses all start from
        // CameraPose::direct, so the world-space displacement applies
        // unchanged to every affected mode. For MODE_TEAM_MATE the seat
        // transform runs on the wingman object: the oracle condition is the
        // tracked object's type record being the player type, which the
        // wingman shares.
        let seat_obj = if self.mode == MODE_TEAM_MATE {
            self.teammate.as_ref().unwrap_or(obj)
        } else {
            obj
        };
        if matches!(
            self.mode,
            MODE_FORWARD_COCKPIT
                | MODE_FULL_SCREEN
                | MODE_LEFT_COCKPIT
                | MODE_RIGHT_COCKPIT
                | MODE_FULL_LEFT
                | MODE_FULL_RIGHT
                | MODE_TEAM_MATE
                | MODE_VR_TRACKING
        ) {
            let (dx, dz, dy) = seat_attachment_displacement(seat_obj, self.seat_lateral_offset);
            pose.x = cg_core::object::object_position_add(pose.x, dx);
            pose.z = cg_core::object::object_position_add(pose.z, dz);
            pose.alt = cg_core::object::object_position_add(pose.alt, dy);
        }

        // `FUN_004b4538` establishes `DAT_00449af4` from the mode-table aux
        // bytes before dispatch. In this host the special high-detail player
        // plot is outside the ordinary object table, so `external` carries
        // the inverse of that exclusion for the local ownship. Team-mate
        // cockpit mode rebinds the tracked object to the wingman; the local
        // player therefore remains visible while the wingman itself is the
        // excluded interior object.
        let row = &MODE_TABLE[self.mode as usize];
        let tracked_is_local_player =
            !(matches!(self.mode, MODE_TEAM_MATE | MODE_EXTERNAL_TEAM_MATE)
                && self.teammate.is_some());
        let missile_override = self.mode == MODE_MISSILE && pose.hidden_ordnance.is_some();
        let excluded = tracked_object_excluded(row.aux5, row.aux6, self.see_blades_from_inside);
        pose.external = missile_override || !tracked_is_local_player || !excluded;
        // Oracle `DAT_00449af4`: the excluded tracked object's table index.
        // The missile-view rebind already carries its own exclusion channel
        // through `hidden_ordnance`, so the tracked slot only applies when
        // the missile view is not overriding. Player-cockpit modes index the
        // player object, which has no mission object-table binding, making
        // the exclusion inert there; team-mate cockpit modes index the
        // wingman/remote-player table entry the cone artifact came from.
        pose.hidden_tracked = if excluded && !missile_override {
            Some(seat_obj.table_index)
        } else {
            None
        };
        pose
    }

    fn cockpit_direct(&self, obj: &ObjectSnapshot) -> CameraPose {
        let mut pose = CameraPose::direct(obj);
        pose.pitch = (obj.pitch as i32).wrapping_add(COCKPIT_PITCH_BIAS);
        pose
    }

    fn cockpit_freelook(&mut self, obj: &ObjectSnapshot, changed: bool) -> CameraPose {
        if changed {
            self.freelook_yaw = 0;
            self.freelook_pitch = 0;
            self.freelook_roll = 0;
        }
        let yaw = obj.yaw.wrapping_sub(self.freelook_yaw as u32);
        let pitch_biased = (obj.pitch as i32).wrapping_add(COCKPIT_PITCH_BIAS);
        let (pitch, roll) = rotate_pitch_roll(
            pitch_biased,
            obj.roll as i32,
            self.freelook_yaw,
            -self.freelook_pitch,
            -self.freelook_roll,
        );
        let mut pose = CameraPose::direct(obj);
        pose.yaw = yaw;
        pose.pitch = pitch;
        pose.roll = roll.clamp(-FREELOOK_ROLL_CLAMP, FREELOOK_ROLL_CLAMP);
        pose
    }

    fn side_cockpit(&self, obj: &ObjectSnapshot, left: bool) -> CameraPose {
        let mut pose = self.cockpit_direct(obj);
        let old_pitch = pose.pitch;
        let old_roll = pose.roll;
        if left {
            pose.yaw = pose.yaw.wrapping_add(1 << 30);
            pose.pitch = -old_roll;
            pose.roll = old_pitch;
        } else {
            pose.yaw = pose.yaw.wrapping_sub(1 << 30);
            pose.pitch = old_roll;
            pose.roll = -old_pitch;
        }
        pose
    }

    fn chase_pose(
        &mut self,
        obj: &ObjectSnapshot,
        changed: bool,
        distance_seed: i64,
        terrain_height: &impl Fn(i32, i32) -> i32,
    ) -> CameraPose {
        if changed {
            self.chase_distance = distance_seed;
            self.seed_smoothed(obj);
            self.tracking_initialized = true;
        }
        let distance = self.chase_distance;
        let yaw = self.smooth_yaw.wrapping_add(self.freelook_yaw as u32);
        let delta = yaw.wrapping_sub(obj.yaw) as i32;
        let (pitch, roll) = rotate_pitch_roll(
            self.smooth_pitch as i32,
            self.smooth_roll as i32,
            delta,
            self.freelook_pitch,
            0,
        );
        // Object/smoothed pitch and the byte-transcribed pullback helper share
        // the oracle positive-nose-up convention.
        let (x, z, alt) = pullback(
            self.smooth_x,
            self.smooth_z,
            self.smooth_alt,
            yaw,
            pitch,
            distance,
        );
        let alt = clamp_terrain(x, z, alt, CHASE_TERRAIN_CLEARANCE, terrain_height);
        let mut pose = CameraPose::direct(obj);
        pose.x = x;
        pose.z = z;
        pose.alt = alt;
        pose.yaw = yaw;
        pose.pitch = pitch;
        pose.roll = roll;
        pose.external = true;
        pose.hud = self.mode == MODE_CHASE;
        pose.target_inset = self.mode == MODE_CHASE;
        pose
    }

    fn spin_pose(
        &mut self,
        obj: &ObjectSnapshot,
        changed: bool,
        terrain_height: &impl Fn(i32, i32) -> i32,
    ) -> CameraPose {
        if changed {
            self.spin_distance = SPIN_DISTANCE_SEED;
            self.spin_yaw = obj
                .yaw
                .wrapping_add((-cg_mission::oracle_angle_degrees_signed(90)) as u32);
            self.spin_pitch = 0;
            self.spin_height = 0;
        }
        let base_alt = cg_core::object::object_position_add(
            cg_core::object::object_position_add(obj.alt, obj.vertical_offset),
            self.spin_height,
        );
        let (x, z, alt) = pullback(
            obj.x,
            obj.z,
            base_alt,
            self.spin_yaw,
            self.spin_pitch,
            self.spin_distance,
        );
        let alt = clamp_terrain(x, z, alt, CHASE_TERRAIN_CLEARANCE, terrain_height);
        let mut pose = CameraPose::direct(obj);
        pose.x = x;
        pose.z = z;
        pose.alt = alt;
        pose.yaw = self.spin_yaw;
        pose.pitch = self.spin_pitch;
        pose.roll = 0;
        pose.external = true;
        pose
    }

    fn enemy_pose(
        &self,
        obj: &ObjectSnapshot,
        target: Option<&ObjectSnapshot>,
        terrain_height: &impl Fn(i32, i32) -> i32,
    ) -> CameraPose {
        let Some(target) = target else {
            return self.cockpit_direct(obj);
        };
        let yaw_toward_player = angle_toward(target.x, target.z, obj.x, obj.z);
        let yaw = yaw_toward_player.wrapping_add(1 << 31);
        let distance = (target.radius * 2).max(2 << 19);
        let horizontal = horizontal_distance(target.x, target.z, obj.x, obj.z).max(1);
        let pitch = ((position_delta32(obj.alt, target.alt) << 20) / horizontal) as i32;
        let (x, z, alt) = pullback(
            target.x,
            target.z,
            cg_core::object::object_position_add(target.alt, target.vertical_offset),
            yaw,
            pitch,
            distance,
        );
        let alt = clamp_terrain(x, z, alt, ENEMY_TERRAIN_CLEARANCE, terrain_height);
        let mut pose = CameraPose::direct(obj);
        pose.x = x;
        pose.z = z;
        pose.alt = alt;
        pose.yaw = yaw;
        pose.pitch = pitch;
        pose.roll = 0;
        pose.external = true;
        pose
    }

    fn your_enemy_pose(
        &self,
        obj: &ObjectSnapshot,
        target: Option<&ObjectSnapshot>,
        terrain_height: &impl Fn(i32, i32) -> i32,
    ) -> CameraPose {
        let Some(target) = target else {
            return self.cockpit_direct(obj);
        };
        let yaw = angle_toward(obj.x, obj.z, target.x, target.z);
        let horizontal = horizontal_distance(obj.x, obj.z, target.x, target.z).max(1);
        let pitch = ((position_delta32(target.alt, obj.alt) << 20) / horizontal) as i32;
        let distance = (obj.radius * 2).max(2 << 19);
        let (x, z, alt) = pullback(
            obj.x,
            obj.z,
            cg_core::object::object_position_add(obj.alt, obj.vertical_offset),
            yaw,
            pitch,
            distance,
        );
        let alt = clamp_terrain(x, z, alt, CHASE_TERRAIN_CLEARANCE, terrain_height);
        let mut pose = CameraPose::direct(obj);
        pose.x = x;
        pose.z = z;
        pose.alt = alt;
        pose.yaw = yaw;
        pose.pitch = pitch;
        pose.roll = 0;
        pose.external = true;
        pose
    }

    /// Fixed-anchor panning camera shared by Fly-by CAM (004b68e8) and Drop
    /// CAM (004b47c1). Both oracle handlers seed a world anchor from velocity
    /// lookahead plus the rotated 40-foot standoff decoded in
    /// [`fixed_camera_anchor_lead`], retain it until the object leaves the
    /// mode-specific octagonal hysteresis radius, and aim at the tracked
    /// object without object-collision clipping.
    fn flyby_pose(
        &mut self,
        obj: &ObjectSnapshot,
        changed: bool,
        drop: bool,
        terrain_height: &impl Fn(i32, i32) -> i32,
    ) -> CameraPose {
        let lookahead_shift = if drop { 6 } else { 8 };
        let (lead_x, lead_z, lead_magnitude) = fixed_camera_anchor_lead(obj, lookahead_shift);
        let threshold = if drop {
            ((lead_magnitude >> 1) * 3).max(FIXED_CAMERA_MIN_RESEED_DISTANCE)
        } else {
            ((lead_magnitude >> 2) * 5).max(FIXED_CAMERA_MIN_RESEED_DISTANCE)
        };
        let desired_x = (obj.x as i32).wrapping_add(lead_x) as i64;
        let desired_z = (obj.z as i32).wrapping_add(lead_z) as i64;
        if drop {
            let reseed = changed
                || self
                    .drop_anchor
                    .map(|(x, z, threshold)| {
                        fixed_camera_reseed_distance(x, z, obj.x, obj.z) > threshold
                    })
                    .unwrap_or(true);
            if reseed {
                self.drop_anchor = Some((desired_x, desired_z, threshold));
            }
            let (x, z, _) = self.drop_anchor.unwrap();
            let terrain = terrain_height(x as i32, z as i32) as i64;
            let alt = terrain + CHASE_TERRAIN_CLEARANCE;
            let mut pose = CameraPose::direct(obj);
            pose.x = x;
            pose.z = z;
            pose.alt = alt;
            pose.yaw = angle_toward(x, z, obj.x, obj.z);
            pose.pitch = pitch_toward(x, z, alt, obj.x, obj.z, obj.alt);
            pose.roll = 0;
            pose.external = true;
            pose
        } else {
            let reseed = changed
                || self
                    .flyby_anchor
                    .map(|(x, z, _, threshold)| {
                        fixed_camera_reseed_distance(x, z, obj.x, obj.z) > threshold
                    })
                    .unwrap_or(true);
            if reseed {
                let alt = (obj.alt as i32)
                    .wrapping_add((obj.vy as i32).wrapping_shl(7))
                    as i64;
                self.flyby_anchor = Some((desired_x, desired_z, alt, threshold));
            }
            let (x, z, mut alt, _) = self.flyby_anchor.unwrap();
            let terrain = terrain_height(x as i32, z as i32) as i64;
            alt = alt.max(terrain + FLYBY_TERRAIN_CLEARANCE);
            let mut pose = CameraPose::direct(obj);
            pose.x = x;
            pose.z = z;
            pose.alt = alt;
            pose.yaw = angle_toward(x, z, obj.x, obj.z);
            pose.pitch = pitch_toward(x, z, alt, obj.x, obj.z, obj.alt);
            pose.roll = 0;
            pose.external = true;
            pose
        }
    }
}

/// Oracle rounded 1/16 smoothing for full-circle angles. The subtraction is
/// wrapping 32-bit before arithmetic shift, so the filter follows the short
/// way around the angular circle.
fn smooth_angle16(current: u32, target: u32) -> u32 {
    let delta = target.wrapping_sub(current) as i32;
    current.wrapping_add(((delta + 8) >> 4) as u32)
}

/// Oracle rounded 1/16 smoothing for one dword object-position lane.
fn smooth_position16(current: i64, target: i64) -> i64 {
    let delta = (target as i32).wrapping_sub(current as i32);
    let step = delta.wrapping_add(8) >> 4;
    cg_core::object::object_position_add(current, i64::from(step))
}

/// Oracle rounded 1/32 smoothing for the dword altitude lane.
fn smooth_position32(current: i64, target: i64) -> i64 {
    let delta = (target as i32).wrapping_sub(current as i32);
    let step = delta.wrapping_add(16) >> 5;
    cg_core::object::object_position_add(current, i64::from(step))
}

/// Signed dword subtraction in an oracle object-position lane.
fn position_delta32(target: i64, reference: i64) -> i64 {
    i64::from((target as i32).wrapping_sub(reference as i32))
}

/// Rotate pitch/roll into a yaw-offset frame using renderer-equivalent
/// 2.30 trig. This is algebraically the oracle's 2.31-table high-multiply
/// followed by doubling. `pitch_adjust`/`roll_adjust` carry the freelook
/// signs used by the individual handlers.
/// Camera-frame trig with exact cardinal values. CORDIC is within one
/// fixed-point ulp but can leave a nonzero residual at the cardinal angles;
/// the oracle's table lookup is exact there, and chase pullback tests depend
/// on that behavior.
fn sin_ratio(angle: u32) -> i64 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 | 2 => 0,
            1 => 1 << 30,
            _ => -(1 << 30),
        }
    } else {
        sin32(angle)
    }
}

fn cos_ratio(angle: u32) -> i64 {
    if angle & ((1 << 30) - 1) == 0 {
        match angle >> 30 {
            0 => 1 << 30,
            2 => -(1 << 30),
            _ => 0,
        }
    } else {
        cos32(angle)
    }
}

fn rotate_pitch_roll(
    pitch: i32,
    roll: i32,
    yaw_offset: i32,
    pitch_adjust: i32,
    roll_adjust: i32,
) -> (i32, i32) {
    let s = sin_ratio(yaw_offset as u32);
    let c = cos_ratio(yaw_offset as u32);
    let scaled = |angle: i32, trig: i64| ((angle as i64 * trig) >> 30) as i32;
    (
        scaled(pitch, c)
            .wrapping_add(scaled(roll, s))
            .wrapping_add(pitch_adjust),
        scaled(roll, c)
            .wrapping_sub(scaled(pitch, s))
            .wrapping_add(roll_adjust),
    )
}

/// Pull the camera backwards along its view direction. Horizontal pullback
/// is attenuated by pitch cosine. The oracle rotation helper applies the
/// longitudinal distance vector as `(+distance*sin(yaw), +distance*cos(yaw))`
/// and ADDS it to camera x/z (004b5761–004b577a). Because oracle camera
/// forward is `(-sin yaw, -cos yaw)`, this positive sine/cosine endpoint is
/// behind the view. The oracle subtracts its `2*distance*imul(pitch_sine)`
/// high-word chain in the positive-nose-up pitch frame used throughout the
/// camera system.
fn pullback(
    base_x: i64,
    base_z: i64,
    base_alt: i64,
    yaw: u32,
    pitch: i32,
    distance: i64,
) -> (i64, i64, i64) {
    let pitch_s = sin_ratio(pitch as u32);
    let pitch_c = cos_ratio(pitch as u32);
    let horizontal = (distance * pitch_c) >> 30;
    let back_x = (horizontal * sin_ratio(yaw)) >> 30;
    let back_z = (horizontal * cos_ratio(yaw)) >> 30;
    let vertical = (distance * pitch_s) >> 30;
    (
        cg_core::object::object_position_add(base_x, back_x),
        cg_core::object::object_position_add(base_z, back_z),
        cg_core::object::object_position_add(base_alt, -vertical),
    )
}

fn clamp_terrain(
    world_x: i64,
    world_z: i64,
    world_alt: i64,
    clearance: i64,
    terrain_height: &impl Fn(i32, i32) -> i32,
) -> i64 {
    world_alt.max(terrain_height(world_x as i32, world_z as i32) as i64 + clearance)
}

fn horizontal_distance(first_x: i64, first_z: i64, second_x: i64, second_z: i64) -> i64 {
    let delta_x = position_delta32(second_x, first_x);
    let delta_z = position_delta32(second_z, first_z);
    // Octant approximation used throughout the oracle: max + 5/16*min.
    let abs_x = delta_x.abs();
    let abs_z = delta_z.abs();
    let (larger, smaller) = if abs_x >= abs_z {
        (abs_x, abs_z)
    } else {
        (abs_z, abs_x)
    };
    larger + smaller * 5 / 16
}

/// Angle whose oracle forward vector points from `(from_x,from_z)` to
/// `(to_x,to_z)`. Oracle yaw zero faces negative world z and positive yaw
/// turns toward negative world x, so the bearing is atan2(-dx,-dz), not the
/// positive-z aviation convention. Uses host floating point only for the
/// low-priority cinematic/enemy camera stubs; the byte-critical chase path is
/// pure integer math.
fn angle_toward(from_x: i64, from_z: i64, to_x: i64, to_z: i64) -> u32 {
    let delta_x = position_delta32(to_x, from_x);
    let delta_z = position_delta32(to_z, from_z);
    let turns = (-delta_x as f64).atan2(-delta_z as f64) / std::f64::consts::TAU;
    (turns * 4294967296.0) as i64 as u32
}

fn pitch_toward(from_x: i64, from_z: i64, from_alt: i64, to_x: i64, to_z: i64, to_alt: i64) -> i32 {
    let horizontal = horizontal_distance(from_x, from_z, to_x, to_z).max(1) as f64;
    let delta_alt = position_delta32(to_alt, from_alt);
    let turns = (delta_alt as f64 / horizontal).atan() / std::f64::consts::TAU;
    (turns * 4294967296.0) as i64 as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj() -> ObjectSnapshot {
        ObjectSnapshot {
            x: 100 << 19,
            z: 200 << 19,
            alt: 50 << 19,
            vx: 0,
            vz: 0,
            vy: 0,
            yaw: 0,
            pitch: 0,
            roll: 0,
            vertical_offset: 0,
            radius: 0,
            table_index: 7,
        }
    }

    fn flat(_: i32, _: i32) -> i32 {
        0
    }

    #[test]
    fn fkey_table_maps_base_and_alt_rows() {
        let mut cam = CameraSystem::new();
        assert_eq!(cam.select_fkey(0, false), Some(0));
        assert_eq!(cam.mode(), MODE_FORWARD_COCKPIT);
        assert_eq!(cam.select_fkey(5, false), Some(MODE_CHASE));
        assert_eq!(cam.mode(), MODE_CHASE);
        assert_eq!(cam.select_fkey(9, true), Some(MODE_MISSILE));
        assert_eq!(cam.mode(), MODE_MISSILE);
        assert_eq!(cam.select_fkey(11, true), Some(MODE_VR_TRACKING));
        assert_eq!(cam.mode(), MODE_VR_TRACKING);
        assert_eq!(cam.select_fkey(12, false), None);
    }

    #[test]
    fn mfd_closeup_key_toggles_back_to_prior_view() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_CHASE);
        cam.select_mode(MODE_LEFT_MFD);
        assert_eq!(cam.mode(), MODE_LEFT_MFD);
        cam.select_mode(MODE_LEFT_MFD);
        assert_eq!(cam.mode(), MODE_CHASE);
    }

    #[test]
    fn primary_mode_hud_and_panel_matrix() {
        let mut cam = CameraSystem::new();
        let ownship = obj();

        cam.select_mode(MODE_FORWARD_COCKPIT);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert!(pose.hud && pose.cockpit_panel && pose.panel_displays);

        cam.select_mode(MODE_FULL_SCREEN);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert!(pose.hud && !pose.cockpit_panel && !pose.panel_displays);

        cam.select_mode(MODE_LEFT_COCKPIT);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert!(pose.hud && pose.cockpit_panel && !pose.panel_displays);

        cam.select_mode(MODE_CHASE);
        cam.update_tracking(&ownship);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert!(pose.hud && !pose.cockpit_panel && pose.external);

        cam.select_mode(MODE_FLYBY);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert!(!pose.hud && !pose.cockpit_panel && pose.external);
    }

    #[test]
    fn byte_table_has_exact_count_and_key_entries() {
        assert_eq!(MODE_TABLE.len(), 0x18);
        assert_eq!(MODE_TABLE[MODE_CHASE as usize].handler, 0x004b5602);
        assert_eq!(MODE_TABLE[MODE_MISSILE as usize].handler, 0x004b5a94);
        assert_eq!(MODE_TABLE[MODE_DROP as usize].handler, 0x004b47c1);
        assert!(MODE_TABLE
            .iter()
            .all(|row| row.aux4 <= 1 && row.aux5 <= 1 && row.aux6 <= 1));
    }

    #[test]
    fn see_blades_unhides_only_aux6_cockpit_rows() {
        let mut cam = CameraSystem::new();
        let ownship = obj();
        for mode in [MODE_FORWARD_COCKPIT, MODE_LEFT_COCKPIT, MODE_RIGHT_COCKPIT] {
            cam.select_mode(mode);
            let pose = cam.compute_pose(&ownship, None, None, flat);
            assert!(
                !pose.external,
                "mode {mode} hides ownship with detail bit off"
            );
            cam.see_blades_from_inside = true;
            let pose = cam.compute_pose(&ownship, None, None, flat);
            assert!(
                pose.external,
                "mode {mode} keeps ownship with detail bit on"
            );
            cam.see_blades_from_inside = false;
        }

        cam.see_blades_from_inside = true;
        for mode in [
            MODE_FULL_SCREEN,
            MODE_LEFT_MFD,
            MODE_LETTERBOX,
            MODE_FULL_LEFT,
        ] {
            cam.select_mode(mode);
            let pose = cam.compute_pose(&ownship, None, None, flat);
            assert!(
                !pose.external,
                "mode {mode} aux6=0 always hides cockpit ownship"
            );
        }
    }

    #[test]
    fn valid_missile_override_leaves_ownship_visible() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_MISSILE);
        let ownship = obj();
        let missile = MissileSnapshot {
            index: 7,
            object: ownship,
        };
        let pose = cam.compute_pose(&ownship, None, Some(missile), flat);
        assert!(
            pose.external,
            "DAT_00449af4 is reassigned to the missile, not the ownship"
        );
        assert_eq!(pose.hidden_ordnance, Some(7));
    }

    #[test]
    fn zoom_uses_oracle_steps_and_clamps() {
        let mut cam = CameraSystem::new();
        cam.zoom_scalar = ZOOM_INITIAL;
        cam.zoom_tick(true, false, false);
        // First positive movement saturates at the byte-decoded maximum,
        // which is just below the initial power-of-two scalar.
        assert_eq!(cam.zoom_scalar, ZOOM_MAX);
        let before = cam.zoom_scalar;
        cam.zoom_tick(false, true, false);
        assert_eq!(cam.zoom_scalar, before - ZOOM_OUT_STEP);
        cam.zoom_scalar = ZOOM_MIN + 1;
        cam.zoom_tick(false, true, false);
        assert_eq!(cam.zoom_scalar, ZOOM_MIN);
    }

    #[test]
    fn tracking_uses_exact_velocity_lookahead_and_rounded_filter() {
        let mut cam = CameraSystem::new();
        let mut ownship = obj();
        cam.update_tracking(&ownship);
        ownship.x += 0x1000;
        ownship.vx = 0x10;
        cam.update_tracking(&ownship);
        let target = ownship.x + ownship.vx * 0x10;
        let expected = (100i64 << 19) + (((target - (100i64 << 19)) + 8) >> 4);
        assert_eq!(cam.smooth_x, expected);
    }

    #[test]
    fn position_tracking_takes_short_signed_dword_path() {
        let mut cam = CameraSystem::new();
        let mut ownship = obj();
        let initial_x = i64::from(i32::MAX) - 0x10;
        ownship.x = initial_x;
        cam.update_tracking(&ownship);

        // Crossing the dword store boundary is a +0x21 object-space step,
        // not a nearly -2^32 jump through every terrain repeat.
        ownship.x = i64::from(i32::MIN) + 0x10;
        cam.update_tracking(&ownship);
        assert_eq!(cam.smooth_x, initial_x + 2);

        let mut zcam = CameraSystem::new();
        let mut zobj = obj();
        let initial_z = i64::from(i32::MIN) + 0x10;
        zobj.z = initial_z;
        zcam.update_tracking(&zobj);
        zobj.z = i64::from(i32::MAX) - 0x10;
        zcam.update_tracking(&zobj);
        assert_eq!(zcam.smooth_z, initial_z - 2);
    }

    #[test]
    fn position_tracking_store_wraps_at_signed_dword_boundary() {
        let mut cam = CameraSystem::new();
        let mut ownship = obj();
        ownship.x = i64::from(i32::MAX) - 1;
        cam.update_tracking(&ownship);

        ownship.x = i64::from(i32::MIN) + 0x1e;
        cam.update_tracking(&ownship);
        assert_eq!(cam.smooth_x, i64::from(i32::MIN));
    }

    #[test]
    fn camera_horizontal_distances_use_signed_dword_deltas() {
        let near_x = i64::from(i32::MAX) - 0x10;
        let across_x = i64::from(i32::MIN) + 0x10;
        assert_eq!(horizontal_distance(near_x, 0, across_x, 0), 0x21);
        assert_eq!(angle_toward(near_x, 0, across_x, 0), 0xc000_0000);
    }

    #[test]
    fn angle_smoothing_takes_short_wrapping_path() {
        let current = 0x0800_0000u32;
        let target = 0xf800_0000u32;
        let next = smooth_angle16(current, target);
        // Wrapped delta is -0x1000_0000 (+45° magnitude short way). After
        // the oracle's +8 rounding and arithmetic shift, the first filter
        // step is exactly -0x0100_0000.
        assert_eq!(next, current.wrapping_sub(0x0100_0000));
    }

    #[test]
    fn chase_entry_seeds_distance_and_pulls_back_cardinally() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_CHASE);
        let ownship = obj();
        cam.update_tracking(&ownship);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert_eq!(cam.chase_distance, CHASE_DISTANCE_SEED);
        assert_eq!(pose.x, ownship.x);
        assert_eq!(pose.z, ownship.z + CHASE_DISTANCE_SEED);
        assert_eq!(pose.alt, ownship.alt);
        assert!(pose.hud);
        assert!(pose.target_inset);
        assert!(pose.external);
    }

    #[test]
    fn chase_terrain_clamp_is_one_cell_minus_two() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_CHASE);
        let mut ownship = obj();
        ownship.alt = 10;
        cam.update_tracking(&ownship);
        let pose = cam.compute_pose(&ownship, None, None, |_, _| 0);
        assert_eq!(pose.alt, CHASE_TERRAIN_CLEARANCE);
    }

    #[test]
    fn chase_pitch_vertical_term_follows_positive_nose_up_frame() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_CHASE);
        let mut ownship = obj();
        // +30 degrees in oracle full-circle units.
        ownship.pitch = 0x1555_5555;
        ownship.alt = 100 << 19;
        cam.update_tracking(&ownship);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        let vertical = (CHASE_DISTANCE_SEED * sin32(ownship.pitch)) >> 30;
        let horizontal = (CHASE_DISTANCE_SEED * cos32(ownship.pitch)) >> 30;
        // Sign conversion is evaluated through the oracle/CORDIC table, so
        // sin(-p) may differ from -sin(p) by one fixed-point ulp.
        assert!(
            (pose.alt - (ownship.alt - vertical)).abs() <= 1,
            "pose.alt={} expected={}",
            pose.alt,
            ownship.alt - vertical
        );
        assert_eq!(pose.z, ownship.z + horizontal);
        // Positive pitch is nose-up in the oracle camera frame, so the
        // backward-pulling camera ends up below the ownship.
        assert!(
            vertical > 0 && pose.alt < ownship.alt,
            "nose-up chase pitch places the camera below the ownship"
        );
    }

    #[test]
    fn side_views_apply_quarter_turn_frame_rotation() {
        let mut cam = CameraSystem::new();
        let mut ownship = obj();
        ownship.pitch = 0x0100_0000;
        ownship.roll = 0x0200_0000;
        cam.select_mode(MODE_LEFT_COCKPIT);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert_eq!(pose.yaw, 0x4000_0000);
        assert_eq!(pose.pitch, -(0x0200_0000i32));
        assert_eq!(pose.roll, ownship.pitch as i32 + COCKPIT_PITCH_BIAS);
    }

    #[test]
    fn lateral_seat_offset_shifts_the_cockpit_eye_horizontally() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_FORWARD_COCKPIT);
        cam.set_seat_lateral_offset(175_000);
        let ownship = obj();
        let offset_pose = cam.compute_pose(&ownship, None, None, flat);
        let mut centerline = CameraSystem::new();
        centerline.select_mode(MODE_FORWARD_COCKPIT);
        let center_pose = centerline.compute_pose(&ownship, None, None, flat);
        // Flat attitude: the offset is purely horizontal - the eye altitude
        // is unchanged, while the horizontal position moves off centerline.
        assert_eq!(offset_pose.alt, center_pose.alt);
        let horizontal_shift = (offset_pose.x - center_pose.x).abs() + (offset_pose.z - center_pose.z).abs();
        assert!(horizontal_shift > 0, "right-seat offset moves the eye off the centerline");
        // Zero offset is byte-identical to the oracle centerline behavior.
        let (x0, z0, y0) = seat_attachment_displacement(&ownship, 0);
        let (x1, z1, y1) = seat_attachment_displacement(&ownship, 175_000);
        assert!((x0, z0) != (x1, z1));
        assert_eq!(y0, y1);
    }

    #[test]
    fn missile_reciprocity_rule_is_exact() {
        assert!(reciprocal_link_valid(7, 1, 3, 3));
        assert!(!reciprocal_link_valid(-1, 1, 3, 3));
        assert!(!reciprocal_link_valid(7, 0, 3, 3));
        assert!(!reciprocal_link_valid(7, 1, 4, 3));
    }

    #[test]
    fn snapshot_geometry_fill_sets_radius_and_vertical_offset() {
        let ownship = obj().with_geometry(0x3000_0000, 0x1_0000);
        assert_eq!(ownship.radius, 0x3000_0000);
        assert_eq!(ownship.vertical_offset, 0x1_0000);
        // The direct primitive copies raw object altitude: oracle cockpit
        // handlers (004b5852/004b4b56) never add type +0x94 to the eye.
        let pose = CameraPose::direct(&ownship);
        assert_eq!(pose.alt, ownship.alt);
    }

    #[test]
    fn vertical_offset_reaches_only_smoothed_and_pullback_cameras() {
        let mut cam = CameraSystem::new();
        let ownship = obj().with_geometry(0, 0x1_0000);
        // Cockpit family: eye altitude is the raw object altitude plus the
        // seat attachment displacement - no +0x94 term.
        cam.select_mode(MODE_FORWARD_COCKPIT);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        let (_, _, seat_disp_alt) = seat_attachment_displacement(&ownship, 0);
        assert_eq!(pose.alt, ownship.alt + seat_disp_alt);
        cam.select_mode(MODE_FULL_SCREEN);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert_eq!(pose.alt, ownship.alt + seat_disp_alt);
        // The smoothed tracking copy does carry +0x94 (004b3bd0), so the
        // chase camera built on it keeps the offset.
        cam.select_mode(MODE_CHASE);
        cam.update_tracking(&ownship);
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert_eq!(pose.alt, ownship.alt + ownship.vertical_offset);
    }

    #[test]
    fn team_mate_view_uses_wingman_snapshot() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_TEAM_MATE);
        assert!(cam.uses_freelook());
        let mut mate = obj();
        mate.x += 0x8000;
        mate.yaw = 0x2000_0000;
        cam.set_teammate_snapshot(Some(mate));
        let pose = cam.compute_pose(&obj(), None, None, flat);
        // The freelook body runs on the wingman: yaw seeds from the mate's
        // transform, and the seat displacement is computed from the mate's
        // attitude as well.
        assert_eq!(pose.yaw, mate.yaw);
        let (dx, dz, dy) = seat_attachment_displacement(&mate, 0);
        assert_eq!(pose.x, mate.x + dx);
        assert_eq!(pose.z, mate.z + dz);
        assert_eq!(pose.alt, mate.alt + dy);
        assert!(pose.external);
        assert!(pose.hud);
        // Oracle `DAT_00449af4`: inside the wingman cockpit the wingman
        // itself is excluded from the object plot (aux5=1, aux6=0).
        assert_eq!(pose.hidden_tracked, Some(mate.table_index));
    }

    #[test]
    fn team_mate_view_falls_back_to_player_without_snapshot() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_TEAM_MATE);
        let ownship = obj();
        let pose = cam.compute_pose(&ownship, None, None, flat);
        assert_eq!(pose.yaw, ownship.yaw);
        assert!(!pose.external);
    }

    #[test]
    fn external_team_mate_chases_wingman() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_EXTERNAL_TEAM_MATE);
        assert!(cam.uses_freelook());
        let mut mate = obj();
        mate.x += 0x8000;
        cam.set_teammate_snapshot(Some(mate));
        // The host feeds the tracking update with the mate snapshot while a
        // team-mate mode owns the tracked-object slot.
        cam.update_tracking(&mate);
        let pose = cam.compute_pose(&obj(), None, None, flat);
        assert_eq!(pose.x, mate.x);
        assert_eq!(pose.z, mate.z + CHASE_DISTANCE_SEED);
        assert!(pose.external);
        // External team-mate rows carry aux5=0: the chased wingman stays
        // in the object plot.
        assert_eq!(pose.hidden_tracked, None);
    }

    #[test]
    fn missile_view_copies_object_and_hides_it() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_MISSILE);
        let mut missile_obj = obj();
        missile_obj.x += 1234;
        missile_obj.yaw = 0x2000_0000;
        let pose = cam.compute_pose(
            &obj(),
            None,
            Some(MissileSnapshot {
                index: 42,
                object: missile_obj,
            }),
            flat,
        );
        assert_eq!(pose.x, missile_obj.x);
        assert_eq!(pose.yaw, missile_obj.yaw);
        assert_eq!(pose.hidden_ordnance, Some(42));
        assert!(!pose.hud);
    }

    #[test]
    fn fixed_camera_stationary_anchor_uses_rotated_oracle_standoff() {
        let ownship = obj();
        let (lead_x, lead_z, magnitude) = fixed_camera_anchor_lead(&ownship, 6);
        // At yaw zero the oracle table index is 85. Its exact 2.31 entries
        // produce high-word corrections -0x2e1411/-0x1adaf4; deterministic
        // CORDIC is allowed a few fixed-point units of table-conversion error.
        assert!((lead_x + 0x2e1411).abs() <= 64, "lead_x={lead_x:#x}");
        assert!((lead_z + 0x1adaf4).abs() <= 64, "lead_z={lead_z:#x}");
        assert!(
            (magnitude - 0x36787b).abs() <= 128,
            "magnitude={magnitude:#x}"
        );
    }

    #[test]
    fn drop_camera_vertical_fall_does_not_collapse_onto_object_plan_position() {
        let mut cam = CameraSystem::new();
        cam.select_mode(MODE_DROP);
        let mut falling = obj();
        let first = cam.compute_pose(&falling, None, None, flat);
        let standoff = horizontal_distance(first.x, first.z, falling.x, falling.z);
        assert!(
            standoff > 35 * 87_381 && standoff < 45 * 87_381,
            "drop-cam horizontal standoff={standoff} ({}ft)",
            standoff / 0x15555
        );

        // Vertical motion alone has no horizontal reseed input. The oracle
        // anchor stays at its laterally offset plan position while the wreck
        // falls past it, instead of sharing the object's x/z column.
        falling.alt -= 500 * 87_381;
        let second = cam.compute_pose(&falling, None, None, flat);
        assert_eq!((second.x, second.z), (first.x, first.z));
        assert!(horizontal_distance(second.x, second.z, falling.x, falling.z) > 35 * 87_381);
    }

    #[test]
    fn fixed_camera_reseed_threshold_scales_with_lead_magnitude() {
        let mut fast = obj();
        fast.vx = 1 << 19;
        let (_, _, drop_magnitude) = fixed_camera_anchor_lead(&fast, 6);
        let drop_threshold = ((drop_magnitude >> 1) * 3).max(FIXED_CAMERA_MIN_RESEED_DISTANCE);
        assert!(
            drop_threshold > FIXED_CAMERA_MIN_RESEED_DISTANCE,
            "fast drop lead must widen the 200ft minimum threshold"
        );

        let (_, _, flyby_magnitude) = fixed_camera_anchor_lead(&fast, 8);
        let flyby_threshold =
            ((flyby_magnitude >> 2) * 5).max(FIXED_CAMERA_MIN_RESEED_DISTANCE);
        assert!(flyby_threshold > drop_threshold);
    }

    #[test]
    fn view_cycle_parse_drops_invalid_entries_and_duplicates() {
        assert_eq!(parse_view_cycle("0,1,5"), vec![0, 1, 5]);
        assert_eq!(parse_view_cycle(" 0x0 , 24, 1, 99, garbage,1 "), vec![0, 1]);
        assert_eq!(parse_view_cycle("none"), Vec::<u8>::new());
        assert_eq!(parse_view_cycle(""), Vec::<u8>::new());
    }

    #[test]
    fn view_cycle_steps_wrap_and_enter_from_outside_the_list() {
        let cycle = [0u8, 1, 5];
        assert_eq!(cycle_mode(&cycle, 0, true), Some(1));
        assert_eq!(cycle_mode(&cycle, 1, true), Some(5));
        assert_eq!(cycle_mode(&cycle, 5, true), Some(0));
        assert_eq!(cycle_mode(&cycle, 0, false), Some(5));
        assert_eq!(cycle_mode(&cycle, 5, false), Some(1));
        // Modes outside the list enter at the head stepping forward and at
        // the tail stepping backward.
        assert_eq!(cycle_mode(&cycle, 17, true), Some(0));
        assert_eq!(cycle_mode(&cycle, 17, false), Some(5));
        assert_eq!(cycle_mode(&[], 0, true), None);
        // A single-entry cycle is a stable jump target in both directions.
        assert_eq!(cycle_mode(&[1], 1, true), Some(1));
        assert_eq!(cycle_mode(&[1], 1, false), Some(1));
    }
}
