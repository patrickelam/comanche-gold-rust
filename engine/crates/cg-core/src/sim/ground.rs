use super::*;
use crate::object::object_flags;
use cg_mission::{
    oracle_angle_degree_fraction_signed as degree_fraction,
    oracle_angle_degrees_signed as degrees,
    position_units_for_feet as feet,
};

/// Ground-AI constants byte-decoded in ai-vehicles-spec. Angles use the
/// 2^32-turn object convention; speeds are object-position units per tick.
const GROUND_ROUTE_CAPTURE_RANGE: i64 = feet(100);
const GROUND_STEER_DEADBAND: i32 = degrees(5);
const WHEELED_DESIRED_SPEED: i64 = 16_384;
const WHEELED_AVOID_SPEED: i64 = 8_596;
pub(super) const WHEELED_STEER_CONTROL: i32 = degrees(30);
pub(super) const WHEELED_AVOID_STEER_CONTROL: i32 = degrees(45);
const TRACKED_DESIRED_SPEED_RAIL: i64 = 1 << 30;
const TRACKED_AVOID_SPEED_RAIL: i64 = 1 << 29;
pub(super) const TRACKED_YAW_RATE_CONTROL: i32 = degree_fraction(1, 4);
pub(super) const TRACKED_AVOID_YAW_RATE: i32 = degree_fraction(3, 8);
pub(crate) const GROUND_PITCH_SLOPE_THRESHOLD: i32 = degrees(35);
const GROUND_ROLL_SLOPE_THRESHOLD: i32 = degrees(25);
pub(super) const WHEELED_SLOPE_STEER_CONTROL: i32 = degrees(22);
/// NANU/SHAL unit chassis constants byte-decoded from body 0045e6d0
/// (ai-vehicles-spec §9). The naval route capture window is far wider
/// than the land chassis, steering uses its own deadband/magnitude pair,
/// and the speed rail is owned by a bang-bang ramp rather than written
/// directly by the route quantum.
const NAVAL_ROUTE_CAPTURE_RANGE: i64 = feet(200);
const NAVAL_STEER_DEADBAND: i32 = degrees(2);
const NAVAL_YAW_RATE_CONTROL: i32 = degree_fraction(1, 16);
const NAVAL_SLOPE_SPEED_RAIL: i64 = 1 << 29;
const NAVAL_ROLL_SLOPE_THRESHOLD: i32 = degrees(30);
const NAVAL_SPEED_RAMP_STEP: u32 = 1 << 22;
const TURRET_SLOW_RATE: i32 = degree_fraction(11, 20);
const TURRET_FAST_RATE: i32 = degree_fraction(7, 5);
/// SHALDAG prefix 0043ac85 servo rates (0043ae49/0043ae57): the SHAL
/// turret slews slower than every other naval/land turret family, and the
/// missile-launcher lane chases at twice these rates (0043aec7 `add ecx,ecx`).
const SHAL_TURRET_SLOW_RATE: i32 = degree_fraction(2, 5);
const SHAL_TURRET_FAST_RATE: i32 = degree_fraction(4, 5);
const TURRET_SERVO_DEADBAND: i32 = degrees(3);
pub(super) const TURRET_FIRE_YAW_TOLERANCE: i32 = degrees(4);
/// Player-ground collision box inward bias: the oriented-rectangle test
/// shrinks both hulls to 7/8 of their raw 3DO bounding-box extents so
/// contact reads against the visual hull rather than the extreme vertices
/// of antennas, barrel tips, and fender corners. Expressed as a numerator
/// over a power-of-two shift for exact integer determinism.
const COLLISION_BOX_INWARD_NUMERATOR: i32 = 7;
const COLLISION_BOX_INWARD_SHIFT: u32 = 3;
/// Player tracked-drive acceleration curve in 16.16 fixed point. Tracked
/// vehicles launch gently, then build power as speed rises: the effective
/// acceleration scale interpolates from 4.87 times the roster rate at a
/// standstill to 23.38 times the roster rate at the directional speed cap.
/// Wheeled vehicles keep their flat roster acceleration.
const TRACKED_LAUNCH_ACCELERATION_SCALE: i64 = (1_i64 << 16) * 487 / 100;
const TRACKED_FULL_SPEED_ACCELERATION_SCALE: i64 = (1_i64 << 16) * 1169 / 50;

/// Speed-dependent player tracked acceleration. The curve is keyed to the
/// directional speed cap rather than the throttle target so a partial-throttle
/// crawl and a full-throttle launch share the same drivetrain model. All
/// arithmetic is deterministic integer math; division is exact enough here
/// because the curve intentionally quantizes sub-unit rates back to one.
fn player_tracked_acceleration_rate(
    acceleration: i64,
    actual_speed: i64,
    speed_cap: i64,
) -> i64 {
    let fixed_one = i64::from(crate::vehicle::FIXED_ONE);
    let cap = speed_cap.max(1);
    let progress = (actual_speed.abs().min(cap) * fixed_one / cap).clamp(0, fixed_one);
    let scale_span = TRACKED_FULL_SPEED_ACCELERATION_SCALE - TRACKED_LAUNCH_ACCELERATION_SCALE;
    let scale = TRACKED_LAUNCH_ACCELERATION_SCALE + scale_span * progress / fixed_one;
    (acceleration.max(1) * scale / fixed_one).max(1)
}

/// Player arcade drive-lane integration, extracted verbatim from the
/// authoritative scan turn so client-side multiplayer prediction can share
/// the exact math. Throttle is signed: positive forward, negative reverse -
/// true reverse comes free with signedness. Writes only the speed and
/// steering servo lanes; chassis motion integration is
/// `player_ground_chassis_tick`.
pub fn player_ground_drive_lanes_tick(
    ai_state: &mut GroundAiState,
    reverse_inverted: &mut bool,
    profile: &crate::vehicle::GroundVehicleProfile,
    input: crate::vehicle::GroundControlInput,
) {
    let drive = profile.drive;
    let speed_cap = if input.throttle >= 0 {
        drive.max_forward_speed
    } else {
        drive.max_reverse_speed
    };
    let mut target_speed = i64::from(input.throttle) * speed_cap / 1020;
    if input.brake {
        target_speed = 0;
    }
    let opposing = target_speed != 0
        && ai_state.actual_speed != 0
        && (target_speed < 0) != (ai_state.actual_speed < 0);
    let rate = if input.brake || opposing {
        drive.brake_deceleration
    } else if target_speed.abs() > ai_state.actual_speed.abs() {
        match profile.chassis {
            crate::vehicle::GroundChassisKind::Tracked => player_tracked_acceleration_rate(
                drive.acceleration,
                ai_state.actual_speed,
                speed_cap,
            ),
            crate::vehicle::GroundChassisKind::Wheeled => drive.acceleration,
        }
    } else {
        drive.coast_deceleration
    };
    let speed_error = target_speed - ai_state.actual_speed;
    ai_state.actual_speed += speed_error.clamp(-rate.max(1), rate.max(1));
    ai_state.desired_speed = target_speed;
    match profile.chassis {
        crate::vehicle::GroundChassisKind::Wheeled => {
            // Steering-angle demand with a servo: the lane integrates
            // toward the commanded angle at the profile steering rate.
            ai_state.desired_turn =
                (i64::from(input.steering) * i64::from(drive.steering_angle_limit) / 1020) as i32;
            let turn_error = ai_state.desired_turn.wrapping_sub(ai_state.actual_turn);
            ai_state.actual_turn = ai_state.actual_turn.wrapping_add(
                turn_error.clamp(-drive.steering_rate, drive.steering_rate),
            );
        }
        crate::vehicle::GroundChassisKind::Tracked => {
            // Direct yaw-rate demand with the car-like reverse inversion
            // hysteresis documented at the scan-turn call site.
            if drive.invert_reverse_steering {
                let engage = -crate::vehicle::ground_speed_mph(5) / 2;
                let release = -crate::vehicle::ground_speed_mph(1);
                if ai_state.actual_speed < engage {
                    *reverse_inverted = true;
                } else if ai_state.actual_speed > release {
                    *reverse_inverted = false;
                }
            } else {
                *reverse_inverted = false;
            }
            let steering = if *reverse_inverted {
                input.steering.wrapping_neg()
            } else {
                input.steering
            };
            let yaw_rate =
                (i64::from(steering) * i64::from(drive.steering_angle_limit) / 1020) as i32;
            ai_state.desired_turn = yaw_rate;
            ai_state.actual_turn = yaw_rate;
        }
    }
}

/// Player arcade chassis integration (spec §4.3), free-function form
/// shared by the authoritative scan turn and client-side prediction.
/// `horizontal_radius` is the vehicle type's collision horizontal radius
/// (the scan turn resolves it through `collision_profile_at`);
/// `contact_probe` is the bilinear terrain contact reader. Collision
/// response is deliberately not part of this integration: contacts are
/// authority-only, exactly like the helicopter prediction contract.
pub fn player_ground_chassis_tick(
    object: &mut crate::object::Object,
    ai_state: &mut GroundAiState,
    profile: &crate::vehicle::GroundVehicleProfile,
    horizontal_radius: i64,
    contact_probe: Option<&dyn Fn(i32, i32) -> i32>,
) {
    if let Some(contact_probe) = contact_probe {
        crate::flight::ground_contact_align(object, |sample_x, sample_z| {
            contact_probe(sample_x, sample_z)
        });
    }
    object.vy = 0;
    ai_state.velocity_accum = ai_state
        .velocity_accum
        .wrapping_add(object.vx)
        .wrapping_add(object.vz);
    let speed = ai_state.actual_speed;
    let speed32 = speed.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    if speed == 0 && !profile.drive.pivot_steering {
        object.vx = 0;
        object.vz = 0;
        return;
    }
    match profile.chassis {
        crate::vehicle::GroundChassisKind::Tracked => {
            if speed != 0 || profile.drive.pivot_steering {
                object.yaw = object.yaw.wrapping_sub(ai_state.actual_turn as u32);
            }
            let scaled_sin = crate::flight::fmul31(speed32, crate::flight::oracle_sin(object.yaw));
            let scaled_cos = crate::flight::fmul31(speed32, crate::flight::oracle_cos(object.yaw));
            let velocity_x = i64::from(scaled_sin.wrapping_neg());
            let velocity_z = i64::from(scaled_cos.wrapping_neg());
            object.vx = velocity_x;
            object.vz = velocity_z;
            object.x = wrapped_position_add(object.x, velocity_x);
            object.z = wrapped_position_add(object.z, velocity_z);
        }
        crate::vehicle::GroundChassisKind::Wheeled => {
            if speed == 0 {
                object.vx = 0;
                object.vz = 0;
                return;
            }
            if ai_state.actual_turn == 0 {
                let scaled_sin = crate::flight::fmul31(speed32, crate::flight::oracle_sin(object.yaw));
                let scaled_cos = crate::flight::fmul31(speed32, crate::flight::oracle_cos(object.yaw));
                let velocity_x = i64::from(scaled_sin.wrapping_neg());
                let velocity_z = i64::from(scaled_cos.wrapping_neg());
                object.vx = velocity_x;
                object.vz = velocity_z;
                object.x = wrapped_position_add(object.x, velocity_x);
                object.z = wrapped_position_add(object.z, velocity_z);
                return;
            }
            let arc_radius = (horizontal_radius as u32).wrapping_sub((horizontal_radius as u32) >> 3) as i32;
            let start_x = object.x as i32;
            let start_z = object.z as i32;
            let mut arc_x = start_x.wrapping_add(crate::flight::fmul31(
                arc_radius,
                crate::flight::oracle_sin(object.yaw),
            ));
            let mut arc_z = start_z.wrapping_add(crate::flight::fmul31(
                arc_radius,
                crate::flight::oracle_cos(object.yaw),
            ));

            let turn_table_index = (ai_state.actual_turn as u32 ^ (1 << 31)) >> 23;
            let turn_table_angle = turn_table_index << 23;
            let cos_speed = crate::flight::fmul31(speed32, crate::flight::oracle_cos(turn_table_angle));
            let sin_speed = crate::flight::fmul31(speed32, crate::flight::oracle_sin(turn_table_angle));

            let numerator = i64::from(sin_speed) * (1i64 << 29);
            let denominator = i64::from(arc_radius) * 2;
            let delta_yaw = if denominator == 0 {
                0
            } else {
                (numerator / denominator) as i32
            };
            object.yaw = object.yaw.wrapping_add(delta_yaw as u32);
            ai_state.last_arc_delta_yaw = delta_yaw;

            arc_x = arc_x.wrapping_add(crate::flight::fmul31(
                cos_speed,
                crate::flight::oracle_sin(object.yaw),
            ));
            arc_z = arc_z.wrapping_add(crate::flight::fmul31(
                cos_speed,
                crate::flight::oracle_cos(object.yaw),
            ));
            arc_x = arc_x.wrapping_sub(crate::flight::fmul31(
                arc_radius,
                crate::flight::oracle_sin(object.yaw),
            ));
            arc_z = arc_z.wrapping_sub(crate::flight::fmul31(
                arc_radius,
                crate::flight::oracle_cos(object.yaw),
            ));

            object.vx = i64::from(arc_x.wrapping_sub(start_x));
            object.vz = i64::from(arc_z.wrapping_sub(start_z));
            object.x = i64::from(arc_x);
            object.z = i64::from(arc_z);
        }
    }
}

/// Manual-mode turret command integration, extracted verbatim from the
/// authoritative scan turn's no-lock branch: input deltas slew the desired
/// lanes absolutely inside the joint limits, and the recenter command
/// walks the yaw command back to the hull centerline at the profile
/// center rate. The servo chase itself is `player_ground_turret_servo_chase`.
pub fn player_ground_manual_turret_tick(
    ai_state: &mut GroundAiState,
    turret: &crate::vehicle::GroundTurretProfile,
    yaw_delta: i32,
    pitch_delta: i32,
    recenter: bool,
) {
    ai_state.desired_turret_yaw = ai_state
        .desired_turret_yaw
        .wrapping_add(yaw_delta as u32 as i32 as u32);
    if let (Some(min), Some(max)) = (turret.yaw_min, turret.yaw_max) {
        ai_state.desired_turret_yaw = (ai_state.desired_turret_yaw as i32).clamp(min, max) as u32;
    }
    ai_state.desired_turret_pitch = ai_state
        .desired_turret_pitch
        .wrapping_add(pitch_delta as i32)
        .clamp(
            turret.joint_pitch_min(ai_state.desired_turret_yaw as i32),
            turret.joint_pitch_max(),
        );
    if recenter {
        ai_state.desired_turret_yaw =
            chase_gun_servo(ai_state.desired_turret_yaw as i32, 0, 0, turret.center_rate) as u32;
        ai_state.desired_turret_pitch =
            chase_gun_servo(ai_state.desired_turret_pitch, 0, 0, turret.center_rate);
    }
}

/// Shared turret servo chase: the actual turret always tracks the
/// commanded angles at the vehicle's traverse rate - no instant aiming
/// (spec §2.2). Runs in every mode, locked or manual, authoritative or
/// predicted.
pub fn player_ground_turret_servo_chase(
    ai_state: &mut GroundAiState,
    turret: &crate::vehicle::GroundTurretProfile,
) {
    ai_state.actual_turret_yaw = chase_gun_servo(
        ai_state.actual_turret_yaw as i32,
        ai_state.desired_turret_yaw as i32,
        TURRET_SERVO_DEADBAND,
        turret.lock_on_rate,
    ) as u32;
    ai_state.actual_turret_pitch = chase_gun_servo(
        ai_state.actual_turret_pitch,
        ai_state.desired_turret_pitch,
        TURRET_SERVO_DEADBAND,
        turret.lock_on_rate,
    );
}

/// NANU prefix 00458e00 missile-arc test 00458e7d: mode 1 is armed when
/// the stale desired turret yaw (target bearing relative to the hull) is
/// inside this front arc.
const NANU_MISSILE_ARC: u32 = degrees(40) as u32;
/// SHAL prefix 0043ac85 arc test 0043ad02: bearings inside this broad arc
/// select the gun-mode comparison; the rear wedge outside it selects the
/// missile-launcher comparison.
const SHAL_GUN_ARC: u32 = degrees(160) as u32;
/// NANU missile constructor launch pitch boost 00459127/0045913c: the hull
/// pitch lane is temporarily raised this much around constructor 004a846d,
/// giving the pop-up launch profile.
const NANU_MISSILE_LAUNCH_PITCH: i32 = degrees(16);
const TURRET_ELEVATION_LOWER: i32 = degrees(1);
const TURRET_ELEVATION_UPPER_GUN1: i32 = degrees(60);
/// GUN2's aim body (0x45a443) is the only one that clamps elevation at the
/// 50° endpoint (byte value 0x238e38c0); GUN1/GUN3/GUN4 share
/// TURRET_ELEVATION_UPPER_GUN1.
const TURRET_ELEVATION_UPPER_GUN2: i32 = degrees(50);
/// Unsigned weighted-range penalty applied to non-high-priority candidates
/// by the ground threat scanner. The ground entry point zeroes the two
/// air/ground class bonuses, so this is the only scanner weight modifier.
pub(super) const GROUND_THREAT_NONPRIORITY_PENALTY: i64 = feet(5_000);

/// Ground-vehicle move verbs decoded from the oracle move table
/// (ai-vehicles-spec §4). The composite verbs select both a weapon helper
/// and a chassis; TRCK/TRAC are the unarmed chassis bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundMoveVerb {
    Trck,
    Trac,
    Wtnk,
    Tgun,
    Wgun,
    Wmsl,
    Tank,
    Tnk2,
    /// Standalone GUN1-4 emplacement verbs (the ZSU/Vulcan and gun-battery
    /// family). Each tick body is weapon-only - it returns directly from
    /// the fire tail with no route controller, avoidance scan, or chassis
    /// integrator, so the emplacement never translates or turns:
    /// GUN1 0045a0e4..0045a442, GUN2 0045a443..0045a799,
    /// GUN3 0045a842..0045abe1, GUN4 0045abe2..0045af2e.
    Gun1,
    Gun2,
    Gun3,
    Gun4,
    /// NANUCHKA move verb (tick 0043a4fb = weapon prefix 00458e00 +
    /// chassis 0045e6d0). The prefix is a combined missile/gun turret
    /// system: pop-up guided missiles inside a ±40° bow arc and a
    /// two-mount tracer gun on precise aim.
    Nanu,
    /// SHALDAG move verb (tick 0043ac7a = weapon prefix 0043ac85 +
    /// chassis 0045e6d0). Shares the NANU chassis. The prefix runs a slow
    /// gun turret plus an independent rear missile-launcher slew lane;
    /// both modes discharge through the tracer constructor.
    Shal,
    /// LCAC/LCAC2 move verb (tick 0043b087). The body 0043b0a6 is
    /// instruction-identical to the naval chassis 0045e6d0 except the
    /// integration rail shift: LCAC uses logical >>15 where NANU/SHAL use
    /// >>16, so landing craft cruise twice as fast at the same rail. No
    /// weapon prefix - landing craft never fire.
    Lcac,
}

impl GroundMoveVerb {
    /// Standalone GUN1-4 emplacement verbs bind weapon-only tick bodies
    /// (ai-behavior-spec move table); unlike the composite vehicle verbs
    /// they have no chassis stage at all.
    fn is_emplacement(self) -> bool {
        matches!(self, Self::Gun1 | Self::Gun2 | Self::Gun3 | Self::Gun4)
    }

    pub fn from_move_verb(verb: &str) -> Option<Self> {
        match verb.to_ascii_uppercase().as_str() {
            "TRCK" => Some(Self::Trck),
            "TRAC" => Some(Self::Trac),
            "WTNK" => Some(Self::Wtnk),
            "TGUN" => Some(Self::Tgun),
            "WGUN" => Some(Self::Wgun),
            "WMSL" => Some(Self::Wmsl),
            "TANK" => Some(Self::Tank),
            "TNK2" => Some(Self::Tnk2),
            "GUN1" => Some(Self::Gun1),
            "GUN2" => Some(Self::Gun2),
            "GUN3" => Some(Self::Gun3),
            "GUN4" => Some(Self::Gun4),
            "NANU" => Some(Self::Nanu),
            "SHAL" => Some(Self::Shal),
            "LCAC" => Some(Self::Lcac),
            _ => None,
        }
    }

    pub(super) fn tracked(self) -> bool {
        matches!(self, Self::Trac | Self::Tgun | Self::Tank | Self::Tnk2)
    }

    /// NANU/SHAL select the naval unit chassis 0045e6d0: direct yaw-rate
    /// steering like TRAC but no obstacle scan, a wider capture window,
    /// slope-driven half-rail, and the per-tick speed-ramp lanes. LCAC's
    /// body is the same chassis with a doubled integration shift, so it
    /// shares every naval branch except the final shift constant.
    pub(super) fn naval(self) -> bool {
        matches!(self, Self::Nanu | Self::Shal | Self::Lcac)
    }

    fn weapon(self) -> GroundWeapon {
        match self {
            Self::Trck | Self::Trac => GroundWeapon::None,
            Self::Tgun | Self::Wgun => GroundWeapon::Gun1,
            Self::Wtnk | Self::Tank => GroundWeapon::Gun2,
            Self::Wmsl | Self::Tnk2 => GroundWeapon::Gun3,
            Self::Gun1 => GroundWeapon::Gun1,
            Self::Gun2 => GroundWeapon::Gun2,
            Self::Gun3 => GroundWeapon::Gun3,
            Self::Gun4 => GroundWeapon::Gun4,
            Self::Nanu => GroundWeapon::Nanu,
            Self::Shal => GroundWeapon::Shal,
            // LCAC has no weapon prefix - the tick is chassis-only.
            Self::Lcac => GroundWeapon::None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroundWeapon {
    None,
    /// GUN1-family tracer tail used by TGUN/WGUN.
    Gun1,
    /// GUN2-family heavier direct-fire helper used by WTNK/TANK.
    Gun2,
    /// GUN3 missile/rocket helper used by WMSL/TNK2.
    Gun3,
    /// GUN4-family two-part rotary tracer used by the standalone GUN4
    /// emplacement. It shares the GUN1 direct-tracer discharge tail
    /// (constructor 004a8ac5, sound parameter 0x0702) but clamps turret
    /// elevation at the 40-degree GUN2/3/4 endpoint, not the GUN1 60-degree
    /// endpoint (ai-vehicles-spec §10-11).
    Gun4,
    /// NANU weapon prefix 00458e00: mode 1 is the pop-up guided-missile
    /// discharge (constructor 004a846d, +16° hull-pitch launch), mode 0 the
    /// GUN1-family tracer gun. Mode is selected per aim quantum by the
    /// ±40° bow-arc test on the stale desired yaw.
    Nanu,
    /// SHAL weapon prefix 0043ac85: both modes discharge tracers through
    /// constructor 004a8ac5. Mode 0 is the bow turret gun (turret mount at
    /// depth 2); mode 1 is the rear launcher, aimed by its own independent
    /// slew lane and selected when the target sits outside the ±160° gun
    /// arc.
    Shal,
}

/// Per-object ground AI state - the independent representation of the
/// oracle parallel arrays DAT_0046bd80/DAT_0046c580 (route/control bytes),
/// DAT_0048ad80 (target), the TRCK/TRAC control rails, and the four turret
/// servo channels. Keeping these outside `Object` preserves the flat object
/// layout used by every behavior while retaining deterministic
/// per-slot state.
/// Player-only manual-turret state for one ground vehicle, keyed by object
/// key like [`GroundAiState`]. The manual aim command itself lives in the
/// AI lane's `desired_turret_*` channels - when no lock is held those lanes
/// ARE the manual command, which is exactly what makes lock loss snap-free:
/// the fire-control overwrite simply stops. Only the lock-on trim and the
/// lock identity needed for target-change detection are player-specific
/// extra state (player-ground-vehicles spec §2.2).
#[derive(Debug, Clone, Copy, Default)]
pub struct PlayerGroundState {
    /// Persistent manual trim added to the lock-on baseline aim solution,
    /// hull-relative yaw in oracle angle units.
    pub trim_yaw: i32,
    pub trim_pitch: i32,
    /// The lock identity the trim belongs to. A change, break, or explicit
    /// recenter zeroes both trim lanes.
    pub last_lock: Option<ObjectId>,
    /// Beam magnetism servo positions relative to the barrel direction, in
    /// oracle angle units. These are the ground analogue of the aircraft
    /// virtual-designator servos: the snap/magnetism correction must sweep
    /// in over a fraction of a second rather than teleporting the beam,
    /// because an in-flight beam rider physically chases whatever line the
    /// lanes describe. The desired offset recomputes every tick from the
    /// live lock, so target motion needs no explicit reset - the chase
    /// simply converges on the moving solution.
    pub beam_magnetism_yaw: i32,
    pub beam_magnetism_pitch: i32,
    /// Per-slot master tick of the most recent accepted discharge. The
    /// cadence gate measures spacing from this lane rather than absolute
    /// phase, so the first trigger press fires immediately and held fire
    /// spaces at the roster cadence. `None` means the slot has never
    /// fired.
    pub last_fire_ticks: [Option<i64>; 8],
    /// Hysteresis lane for the tracked reverse-steering inversion. The
    /// inversion engages only once the vehicle is genuinely backing up
    /// and releases on the crawl back toward a stop, so stationary pivot
    /// work with a slightly-off-center stick never flips the steering
    /// sign mid-turn.
    pub reverse_inverted: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct GroundAiState {
    pub move_verb: GroundMoveVerb,
    /// DAT_0046bd80: compiled waypoint index; zero means no active route.
    pub route: u8,
    /// DAT_0046c580: POS/SETA control bitmask.
    pub control: u8,
    /// DAT_0048ad80 analogue: current target object.
    pub target: Option<ObjectId>,
    /// DAT_0048cd80 analogue: the most recent displaced target.
    pub previous_target: Option<ObjectId>,
    pub(super) desired_speed: i64,
    pub(super) actual_speed: i64,
    pub(super) desired_turn: i32,
    pub(super) actual_turn: i32,
    /// DAT_00490d80 analogue: cumulative sum of the previous horizontal
    /// velocity components, written before chassis integration each tick.
    pub(super) velocity_accum: i64,
    /// DAT_00488d80 analogue in wheeled TRCK: the circular-arc yaw delta
    /// produced by the most recent turning integration. In tracked TRAC the
    /// same oracle lane is the direct yaw-control value represented by
    /// `actual_turn` here.
    pub(super) last_arc_delta_yaw: i32,
    /// Oracle engine-sound channels derived from wheeled actual speed. They
    /// have no renderer interface yet, but their deterministic state is part
    /// of the byte-decoded chassis tick.
    pub(super) engine_sound_pitch: i32,
    pub(super) engine_sound_volume: u8,
    /// Desired and actual turret yaw relative to the hull, 2^32-turn units.
    pub desired_turret_yaw: u32,
    pub actual_turret_yaw: u32,
    /// Desired and actual turret elevation in the oracle positive-up signed
    /// angle convention.
    pub desired_turret_pitch: i32,
    pub actual_turret_pitch: i32,
    pub(super) fire_request: u8,
    /// DAT_0046ed87 analogue: the naval prefix fire-mode byte. Zero selects
    /// the gun discharge, one the missile(-launcher) discharge. Written per
    /// aim quantum by the NANU/SHAL arc tests; unused by the land GUN
    /// family.
    pub(super) fire_mode: u8,
    /// DAT_00472d80 analogue: the SHALDAG rear missile-launcher slew lane,
    /// chasing the desired yaw at twice the turret rate. NANU never servos
    /// it - its gun discharge merely copies the actual turret yaw through
    /// the lane for the constructor - so only SHAL keeps persistent state
    /// here.
    pub(super) launcher_slew_yaw: i32,
    pub(super) barrel_parity: bool,
    /// Cursor into the player weapon profile's muzzle mount table: each
    /// accepted cannon shot advances it modulo the table length so
    /// multi-barrel mounts alternate their fire across the visual barrels.
    /// Zero-length tables never advance it. This is player-roster state
    /// with no oracle lane analogue; NPC discharges keep the byte-exact
    /// barrel-parity behavior.
    pub(super) mount_cursor: u8,
    pub(super) recoil_primary: u8,
    pub(super) recoil_secondary: u8,
    /// Naval chassis ramp lanes (0045e841..886): bit 1 of the per-slot
    /// 8-byte record at DAT_0046ed86 arms the slew; bit 3 of the
    /// DAT_004a3580 byte selects its direction. Armed by the route
    /// quantum whenever desired speed differs from the 0x40000000 rail.
    pub(super) speed_ramp_armed: bool,
    pub(super) speed_ramp_reverse: bool,
}

impl GroundAiState {
    /// DAT_00474d80 analogue consumed by the oracle TIRE plot as the
    /// steerable-wheel yaw. The negation itself belongs to the plot routine
    /// (`attach-verbs-spec` §6), so renderers receive the raw lane here.
    pub fn steering_angle(&self) -> u32 {
        self.actual_turn as u32
    }

    /// Signed speed lane. The drivetrain servos are player-prediction and
    /// replication state as well as chassis mechanics, so the lane needs a
    /// public reader outside the sim module tree.
    pub fn actual_speed(&self) -> i64 {
        self.actual_speed
    }

    /// Client-side prediction seed: reconstruct the drivetrain and turret
    /// servo lanes an authoritative replication lane carries. Everything
    /// else starts neutral exactly like `new` - route control, fire state,
    /// and recoil are authority-only and never predicted. `desired_turn`
    /// seeds equal to `actual_turn`: it is not replicated, and the steering
    /// servo converges within a few ticks regardless.
    pub fn prediction_seed(
        move_verb: GroundMoveVerb,
        actual_speed: i64,
        actual_turn: i32,
        desired_turret_yaw: u32,
        actual_turret_yaw: u32,
        desired_turret_pitch: i32,
        actual_turret_pitch: i32,
    ) -> Self {
        let mut state = Self::new(move_verb, 0, 0);
        state.desired_speed = actual_speed;
        state.actual_speed = actual_speed;
        state.desired_turn = actual_turn;
        state.actual_turn = actual_turn;
        state.desired_turret_yaw = desired_turret_yaw;
        state.actual_turret_yaw = actual_turret_yaw;
        state.desired_turret_pitch = desired_turret_pitch;
        state.actual_turret_pitch = actual_turret_pitch;
        state
    }

    pub(super) fn new(move_verb: GroundMoveVerb, route: u8, control: u8) -> Self {
        GroundAiState {
            move_verb,
            route,
            control,
            target: None,
            previous_target: None,
            desired_speed: 0,
            actual_speed: 0,
            desired_turn: 0,
            actual_turn: 0,
            velocity_accum: 0,
            last_arc_delta_yaw: 0,
            engine_sound_pitch: 0,
            engine_sound_volume: 0,
            desired_turret_yaw: 0,
            actual_turret_yaw: 0,
            desired_turret_pitch: 0,
            actual_turret_pitch: 0,
            fire_request: 0,
            fire_mode: 0,
            launcher_slew_yaw: 0,
            barrel_parity: false,
            mount_cursor: 0,
            recoil_primary: 0,
            recoil_secondary: 0,
            speed_ramp_armed: false,
            speed_ramp_reverse: false,
        }
    }

    /// Reconstruct the presentation-visible channel of a ground AI lane.
    /// Chassis mechanics and recoil internals start neutral because they are
    /// not presentation authority; steering, target links, and turret servo
    /// lanes are the typed state renderers consume.
    pub fn presentation_snapshot(
        move_verb: GroundMoveVerb,
        route: u8,
        control: u8,
        target: Option<ObjectId>,
        steering_angle: u32,
        desired_turret_yaw: u32,
        actual_turret_yaw: u32,
        desired_turret_pitch: i32,
        actual_turret_pitch: i32,
    ) -> Self {
        let mut state = Self::new(move_verb, route, control);
        state.target = target;
        state.actual_turn = steering_angle as i32;
        state.desired_turret_yaw = desired_turret_yaw;
        state.actual_turret_yaw = actual_turret_yaw;
        state.desired_turret_pitch = desired_turret_pitch;
        state.actual_turret_pitch = actual_turret_pitch;
        state
    }
}

impl Sim {
    /// Ground route-control update shared by TRCK and TRAC. The oracle
    /// recalculates waypoint steering on the object-phased 32-tick quantum
    /// and leaves the control rails untouched between quanta.
    pub(super) fn update_ground_route_control(
        &mut self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &mut GroundAiState,
    ) {
        if self.ground_phase_tick(index) & 31 != 0 {
            return;
        }
        // TRAC and the naval chassis both drive the direct yaw-rate lane
        // (DAT_00488d80); only the wheeled TRCK model uses the steering
        // servo lanes cleared here.
        let direct_yaw = ai_state.move_verb.tracked() || ai_state.move_verb.naval();
        if ai_state.route == 0 {
            ai_state.desired_speed = 0;
            ai_state.desired_turn = 0;
            if direct_yaw {
                ai_state.actual_turn = 0;
            }
            return;
        }
        let Some((waypoint_x, waypoint_z)) = self.compiled_waypoint_position(ai_state.route) else {
            ai_state.desired_speed = 0;
            ai_state.desired_turn = 0;
            if direct_yaw {
                ai_state.actual_turn = 0;
            }
            return;
        };

        if ai_state.move_verb.naval() {
            // 0045e6fc..713: the naval route quantum never writes the
            // speed rail; it only arms the per-tick ramp whenever the
            // rail deviates from 0x40000000.
            if ai_state.desired_speed != TRACKED_DESIRED_SPEED_RAIL {
                ai_state.speed_ramp_armed = true;
            }
        } else if ai_state.move_verb.tracked() {
            ai_state.desired_speed = TRACKED_DESIRED_SPEED_RAIL;
        } else {
            ai_state.desired_speed = if ai_state.control & 128 != 0 {
                WHEELED_DESIRED_SPEED * 2
            } else {
                WHEELED_DESIRED_SPEED
            };
        }

        let delta_x = wrapped_position_delta(waypoint_x - object.x);
        let delta_z = wrapped_position_delta(waypoint_z - object.z);
        let waypoint_distance = octagonal_hdist(delta_x, delta_z);
        let capture_range = if ai_state.move_verb.naval() {
            NAVAL_ROUTE_CAPTURE_RANGE
        } else {
            GROUND_ROUTE_CAPTURE_RANGE
        };
        if waypoint_distance <= capture_range {
            if let Some(unit) = object.unit {
                self.set_waypoint_latch(unit, UnitRef(ai_state.route as u32));
            }
            // DAT_004606b0 consumption: 0xff means sequential next; any
            // other byte is an explicit compiler link. The mission-derived
            // representation used here links each group's final populated
            // waypoint back to that group's base entry.
            let route_link = self.compiled_route_link(ai_state.route);
            ai_state.route = if route_link == u8::MAX {
                ai_state.route.wrapping_add(1)
            } else {
                route_link
            };
            // The oracle movement body writes DAT_0046bd80 in place - the
            // advanced byte is the same slot lane the POS loader seeded and
            // every later reader sees.
            let route_slot_id = crate::object::ObjectId { index, generation: 0 };
            let (_, control_lane) = self.objects.route_control(route_slot_id).unwrap_or((0, 0));
            self.objects.write_route_control(route_slot_id, ai_state.route, control_lane);
            // The capture-range branch in both oracle bodies
            // (0045e048:77-87, 0045e476:77-87) advances the route byte and
            // sets the waypoint latch only - the turn-control lanes keep
            // whatever residue the last writer (steering or avoidance)
            // left behind.
            return;
        }

        let bearing = bearing32(delta_x, delta_z);
        let yaw_error = bearing.wrapping_sub(object.yaw) as i32;
        // Byte sequence 0045e12e..152 / 0045e55d..581 / 0045e799..7ad:
        // select same-sign ±K first, then execute an unconditional final
        // NEG. Consequently the stored control opposes the bearing error.
        // The deadband test uses the oracle sign-xor pseudoabs and a
        // strict-below branch.
        let (steer_deadband, control_magnitude) = if ai_state.move_verb.naval() {
            (NAVAL_STEER_DEADBAND as u32, NAVAL_YAW_RATE_CONTROL)
        } else if ai_state.move_verb.tracked() {
            (GROUND_STEER_DEADBAND as u32, TRACKED_YAW_RATE_CONTROL)
        } else {
            (GROUND_STEER_DEADBAND as u32, WHEELED_STEER_CONTROL)
        };
        let steering_command = if pseudoabs32(yaw_error) < steer_deadband {
            0
        } else if yaw_error >= 0 {
            control_magnitude.wrapping_neg()
        } else {
            control_magnitude
        };
        ai_state.desired_turn = steering_command;
        if direct_yaw {
            // TRAC and the naval chassis treat the control rail as the
            // direct yaw-rate increment rather than the wheeled model's
            // slow steering servo.
            ai_state.actual_turn = steering_command;
        }
    }

    /// Proximity avoidance correction. Reproduces the oracle `0044ff83`
    /// sorted-neighbour scan plus the `00450054` per-candidate box test:
    /// the x-sorted table is walked outward from a cursor seeded by the
    /// object's stale `DAT_0044dba8` rank - forward over cursor
    /// `insert+5` then backward from `insert+4` - each flags-`0x02`
    /// candidate terminates the walk when its live x-delta exceeds
    /// `0x10aaa68`, otherwise it is evaluated against the
    /// `2*coarse_self + coarse_candidate` three-axis box. The candidate
    /// under test at scan end is the oracle's `unaff_ESI` blocker, and
    /// avoidance engages only when that final evaluation was in-box.
    pub(super) fn apply_ground_obstacle_avoidance(
        &self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &mut GroundAiState,
    ) {
        let Some((delta_x, delta_z)) = self.ground_obstacle_blocker(index, object) else {
            return;
        };
        let obstacle_bearing = bearing32(delta_x, delta_z);
        let yaw_error = obstacle_bearing.wrapping_sub(object.yaw) as i32;
        // Byte-exact output at 0045e183..194 / 0045e5b0..5c1:
        // `signmask(error) xor K`. Positive error therefore stores +K;
        // negative error stores bitwise-not-K (-K-1), not exact -K.
        let avoidance_control = |control: i32| ((yaw_error >> 31) ^ control) as i32;
        if ai_state.move_verb.tracked() {
            ai_state.desired_speed = TRACKED_AVOID_SPEED_RAIL;
            ai_state.actual_turn = avoidance_control(TRACKED_AVOID_YAW_RATE);
            ai_state.desired_turn = ai_state.actual_turn;
        } else {
            ai_state.desired_speed = WHEELED_AVOID_SPEED;
            ai_state.desired_turn = avoidance_control(WHEELED_AVOID_STEER_CONTROL);
        }
    }

    /// The `0044ff83`/`00450054` blocker scan. `00450054` exits on the first
    /// in-box candidate with a `pop; stc; ret` stack unwind - the walk stops
    /// immediately, CF=1 tells the body to write the avoidance lanes, and
    /// `unaff_ESI` is that candidate. Returns the horizontal delta from `object`
    /// to the first in-box candidate in walk order, or None (CF=0 paths:
    /// walk exhausted or an out-of-window candidate in the backward pass).
    fn ground_obstacle_blocker(
        &self,
        index: u32,
        object: &crate::object::Object,
    ) -> Option<(i64, i64)> {
        let sorted_entries = &self.neighbor_xsort_entries;
        let entry_count = sorted_entries.len();
        if entry_count == 0 {
            return None;
        }
        // The skip loop is seeded by the slot's possibly-stale one-based
        // rank cell and corrects forward only (`uVar3` lands one entry
        // before the first x-key above the object's live x).
        let rank_seed = self.neighbor_xsort_ranks.get(&index).copied().unwrap_or(0) as usize;
        let subject_x_key = object.x as i32 as u32;
        let mut next_cursor = rank_seed;
        let mut insert_cursor;
        loop {
            insert_cursor = next_cursor;
            next_cursor = insert_cursor + 1;
            if next_cursor >= entry_count || sorted_entries[next_cursor].0 > subject_x_key {
                break;
            }
        }
        // Same five-entry guard ring as the ordnance scans: real entries
        // live at cursors 5..count+5; the low guard sources one slot early.
        let ring_slot = |ring_cursor: usize| -> usize {
            if entry_count >= 6 {
                if ring_cursor < 5 {
                    entry_count + ring_cursor - 6
                } else if ring_cursor < entry_count + 5 {
                    ring_cursor - 5
                } else {
                    ring_cursor - (entry_count + 5)
                }
            } else {
                (ring_cursor as isize - 5).rem_euclid(entry_count as isize) as usize
            }
        };
        let subject_width = self.collision_profile_at(index, object).coarse_radius as u32;
        // Ok(false) = skip candidate, Ok(true) = x-window terminator,
        // Err((delta_x,delta_z)) = in-box → the box test's pop/stc/ret ends the walk
        // with this candidate as the blocker.
        let evaluate_candidate = |candidate_slot: u32| -> Result<bool, (i64, i64)> {
            if candidate_slot == index {
                return Ok(false);
            }
            // Candidate lanes are read live: the oracle loop integrates
            // lower-indexed objects before the subject's verb runs, so a
            // window candidate's post-verb position is what the box test
            // sees - not the epoch-start snapshot row.
            let Some(candidate) = self.objects.get_index(candidate_slot) else {
                return Ok(false);
            };
            let (candidate_x, candidate_z, candidate_alt, candidate_flags) =
                (candidate.x, candidate.z, candidate.alt, candidate.flags);
            if candidate_flags & object_flags::COLLIDABLE == 0 {
                return Ok(false);
            }
            if pseudoabs32((candidate_x as i32).wrapping_sub(object.x as i32)) > cg_mission::position_units_for_feet(200) as u32 {
                return Ok(true);
            }
            let delta_x = i64::from(position_delta32(candidate_x, object.x));
            let candidate_width = self
                .objects
                .get_index(candidate_slot)
                .map(|candidate| {
                    self.collision_profile_at(candidate_slot, candidate)
                        .coarse_radius as u32
                })
                .unwrap_or(0);
            let axis_bound = subject_width.wrapping_mul(2).wrapping_add(candidate_width);
            let delta_z = i64::from(position_delta32(candidate_z, object.z));
            let delta_alt = i64::from((candidate_alt as i32).wrapping_sub(object.alt as i32));
            if pseudoabs32(delta_x as i32) < axis_bound
                && pseudoabs32(delta_z as i32) < axis_bound
                && pseudoabs32(delta_alt as i32) < axis_bound
            {
                return Err((delta_x, delta_z));
            }
            Ok(false)
        };
        // Forward pass: cursors insert+5 up to the padded end
        // (`DAT_00449b74` = count+10); an out-of-window candidate drops into
        // the backward pass rather than ending the scan.
        let mut scan_cursor = insert_cursor + 5;
        while scan_cursor < entry_count + 10 {
            match evaluate_candidate(sorted_entries[ring_slot(scan_cursor)].1) {
                Err(blocker) => return Some(blocker),
                Ok(true) => break,
                Ok(false) => scan_cursor += 1,
            }
        }
        // Backward pass: cursors insert+4 down to and including 0; an
        // out-of-window candidate returns CF=0 - no blocker.
        let mut scan_cursor = insert_cursor as isize + 4;
        while scan_cursor >= 0 {
            match evaluate_candidate(sorted_entries[ring_slot(scan_cursor as usize)].1) {
                Err(blocker) => return Some(blocker),
                Ok(true) => return None,
                Ok(false) => scan_cursor -= 1,
            }
        }
        None
    }

    /// Chassis integration for TRCK/TRAC. Terrain/slope correction runs
    /// before the drive integrator in the oracle movement bodies. Wheeled
    /// vehicles use exact circular-arc integration; tracked vehicles use the
    /// direct-drive rail arithmetic with logical shifts and raw multiply-high
    /// trig products.
    pub(super) fn integrate_ground_vehicle(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut GroundAiState,
    ) {
        if ai_state.route == 0 {
            // Unrouted drive-target clear is per-tick in both chassis
            // bodies. TRAC (0045e476:64) additionally clears the yaw-control
            // and velocity lanes and returns before the integration tail.
            // TRCK (0045e048:63) clears only the desired-speed/steer lanes
            // and skips the routed branch - including terrain alignment -
            // while still running the decayed-rail integration tail.
            ai_state.desired_speed = 0;
            if ai_state.move_verb.tracked() || ai_state.move_verb.naval() {
                ai_state.actual_turn = 0;
                object.vx = 0;
                object.vz = 0;
                object.vy = 0;
                return;
            }
            ai_state.desired_turn = 0;
        } else if self.ground_phase_tick(index) & 15 == 0 {
            // Terrain contact/alignment uses the same object-index-XORed
            // behavior cadence cell as route control and lives inside the
            // oracle's routed else-branch. The probes sample the bilinear
            // reader 0042caf6 like the aircraft contact path, not the
            // packed-cell direct reader behind `terrain_height`.
            if let Some(services) = self.flight.as_ref() {
                let contact_probe = self
                    .ground_contact_height
                    .as_deref()
                    .unwrap_or(&*services.terrain_height);
                crate::flight::ground_contact_align(object, |sample_x, sample_z| {
                    contact_probe(sample_x, sample_z)
                });
            }
            let pitch_mag = pseudoabs32(object.pitch as i32);
            let roll_mag = pseudoabs32(object.roll as i32);
            if ai_state.move_verb.tracked() {
                // TRAC injects only the positive sign-xor pseudoabs slope
                // magnitude into its direct yaw-control lane. The direction
                // of the slope is deliberately not preserved. Byte audit
                // 0045e60c..45e647: the pitch branch also zeroes EBP, the
                // preloaded roll threshold - whenever pitch exceeds 35° the
                // roll test fires on ANY nonzero roll magnitude, and its
                // smaller >>5 overwrite replaces the pitch >>4 value. This
                // ordering is what lets a steep-slope spin collapse as the
                // attitude redistribution rotates slope into the pitch axis.
                let mut roll_threshold = GROUND_ROLL_SLOPE_THRESHOLD as u32;
                if pitch_mag > GROUND_PITCH_SLOPE_THRESHOLD as u32 {
                    roll_threshold = 0;
                    ai_state.actual_turn = (pitch_mag >> 4) as i32;
                }
                if roll_mag > roll_threshold {
                    ai_state.actual_turn = (roll_mag >> 5) as i32;
                }
            } else if ai_state.move_verb.naval() {
                // Naval chassis 0045e7ed..841: either slope over its
                // threshold halves the speed rail and injects the positive
                // pseudoabs slope magnitude (>>5 for both axes) into the
                // direct yaw-control lane - the same unsigned-magnitude
                // spin quirk as TRAC.
                if pitch_mag > GROUND_PITCH_SLOPE_THRESHOLD as u32 {
                    ai_state.actual_turn = (pitch_mag >> 5) as i32;
                    ai_state.desired_speed = NAVAL_SLOPE_SPEED_RAIL;
                }
                if roll_mag > NAVAL_ROLL_SLOPE_THRESHOLD as u32 {
                    ai_state.actual_turn = (roll_mag >> 5) as i32;
                    ai_state.desired_speed = NAVAL_SLOPE_SPEED_RAIL;
                }
            } else {
                // TRCK slope correction: steep pitch makes the following
                // roll test easy; otherwise roll uses the 25° threshold.
                // The byte-audited correction sign quirk is documented below.
                let mut roll_threshold = GROUND_ROLL_SLOPE_THRESHOLD as u32;
                if pitch_mag > GROUND_PITCH_SLOPE_THRESHOLD as u32 {
                    roll_threshold = 0;
                    ai_state.desired_turn = WHEELED_SLOPE_STEER_CONTROL;
                }
                if roll_mag > roll_threshold {
                    // Byte audit 0045e1f2..45e20e: the sign mask is taken
                    // from EAX after EAX already holds the nonnegative
                    // sign-xor roll pseudoabs. Ordinary roll slopes therefore
                    // always store +K regardless of the original roll sign.
                    // This is an oracle defect, preserved intentionally.
                    ai_state.desired_turn = WHEELED_SLOPE_STEER_CONTROL;
                }
            }
        }

        if ai_state.move_verb.naval() && ai_state.speed_ramp_armed {
            // 0045e841..886 per-tick slew: step the dword speed lane by
            // ±0x400000 in the direction selected at DAT_004a3580 bit 3.
            // A result above the 0x40000000 rail (unsigned) disarms the
            // ramp and toggles the direction bit instead of storing.
            let step = if ai_state.speed_ramp_reverse {
                NAVAL_SPEED_RAMP_STEP.wrapping_neg()
            } else {
                NAVAL_SPEED_RAMP_STEP
            };
            let next = (ai_state.desired_speed as u32).wrapping_add(step);
            if next <= TRACKED_DESIRED_SPEED_RAIL as u32 {
                ai_state.desired_speed = i64::from(next);
            } else {
                ai_state.speed_ramp_armed = false;
                ai_state.speed_ramp_reverse = !ai_state.speed_ramp_reverse;
            }
        }

        // Both bodies zero the vertical motion-state lane and accumulate the
        // sum of the previous horizontal velocity arrays before integrating.
        object.vy = 0;
        ai_state.velocity_accum = ai_state
            .velocity_accum
            .wrapping_add(object.vx)
            .wrapping_add(object.vz);

        if ai_state.move_verb.tracked() || ai_state.move_verb.naval() {
            // TRAC: yaw control is subtracted, control bit 0x80 doubles only
            // at integration time, the rail uses a logical >>16, and the trig
            // products are raw signed high dwords with no mul31 doubling.
            // LCAC byte audit 0043b2a1: its integration shifts the rail by
            // 0x0f instead of 0x10 - the one difference from the shared
            // naval chassis - so a landing craft cruises twice as fast.
            object.yaw = object.yaw.wrapping_sub(ai_state.actual_turn as u32);
            let mut speed_rail = ai_state.desired_speed as u32;
            if ai_state.control & 128 != 0 {
                speed_rail = speed_rail.wrapping_mul(2);
            }
            let rail_shift = if ai_state.move_verb == GroundMoveVerb::Lcac { 15 } else { 16 };
            let scaled_speed = (speed_rail >> rail_shift) as i32;
            let scaled_sin = signed_high_product(scaled_speed, crate::flight::oracle_sin(object.yaw));
            let scaled_cos = signed_high_product(scaled_speed, crate::flight::oracle_cos(object.yaw));
            let velocity_x = i64::from(scaled_sin.wrapping_neg());
            let velocity_z = i64::from(scaled_cos.wrapping_neg());
            object.vx = velocity_x;
            object.vz = velocity_z;
            object.x = wrapped_position_add(object.x, velocity_x);
            object.z = wrapped_position_add(object.z, velocity_z);
            return;
        }

        // TRCK speed and steering inertia: arithmetic error shifts of 1/64
        // and 1/32 respectively.
        let speed_error = ai_state.actual_speed - ai_state.desired_speed;
        ai_state.actual_speed -= speed_error >> 6;
        let turn_error = ai_state.actual_turn.wrapping_sub(ai_state.desired_turn);
        ai_state.actual_turn = ai_state.actual_turn.wrapping_sub(turn_error >> 5);

        // Engine sound state is a pure function of actual forward speed.
        let speed_raw = ai_state.actual_speed as i32;
        ai_state.engine_sound_pitch = speed_raw.wrapping_add(1).wrapping_mul(2);
        let volume_raw = (10i32 - (speed_raw >> 12)) as u8 as i32;
        ai_state.engine_sound_volume = volume_raw.max(4) as u8;

        if ai_state.actual_speed <= 1228 {
            object.vx = 0;
            object.vz = 0;
            return;
        }

        if ai_state.actual_turn == 0 {
            // Straight motion uses the doubled multiply-high primitive
            // (mul31) and the oracle physical-forward negation.
            let scaled_sin = crate::flight::fmul31(speed_raw, crate::flight::oracle_sin(object.yaw));
            let scaled_cos = crate::flight::fmul31(speed_raw, crate::flight::oracle_cos(object.yaw));
            let velocity_x = i64::from(scaled_sin.wrapping_neg());
            let velocity_z = i64::from(scaled_cos.wrapping_neg());
            object.vx = velocity_x;
            object.vz = velocity_z;
            object.x = wrapped_position_add(object.x, velocity_x);
            object.z = wrapped_position_add(object.z, velocity_z);
            return;
        }

        // Byte-exact circular-arc motion. type+0xa4 is seven eighths of the
        // first-part horizontal radius type+0x90; the collision registration
        // already carries that exact source radius.
        let horizontal_radius = self.collision_profile_at(index, object).horizontal_radius as u32;
        let arc_radius = horizontal_radius.wrapping_sub(horizontal_radius >> 3) as i32;
        let start_x = object.x as i32;
        let start_z = object.z as i32;
        let mut arc_x = start_x.wrapping_add(crate::flight::fmul31(
            arc_radius,
            crate::flight::oracle_sin(object.yaw),
        ));
        let mut arc_z = start_z.wrapping_add(crate::flight::fmul31(
            arc_radius,
            crate::flight::oracle_cos(object.yaw),
        ));

        let turn_table_index = (ai_state.actual_turn as u32 ^ (1 << 31)) >> 23;
        let turn_table_angle = turn_table_index << 23;
        let cos_speed = crate::flight::fmul31(speed_raw, crate::flight::oracle_cos(turn_table_angle));
        let sin_speed = crate::flight::fmul31(speed_raw, crate::flight::oracle_sin(turn_table_angle));

        let numerator = i64::from(sin_speed) * (1i64 << 29);
        let denominator = i64::from(arc_radius) * 2;
        // Stock wheeled type records have nonzero radius. Rust cannot carry
        // the oracle's x86 #DE fault forward, so the zero case is inert here;
        // all nonzero quotients use the same truncation-toward-zero as idiv.
        let delta_yaw = if denominator == 0 {
            0
        } else {
            (numerator / denominator) as i32
        };
        object.yaw = object.yaw.wrapping_add(delta_yaw as u32);
        ai_state.last_arc_delta_yaw = delta_yaw;

        arc_x = arc_x.wrapping_add(crate::flight::fmul31(
            cos_speed,
            crate::flight::oracle_sin(object.yaw),
        ));
        arc_z = arc_z.wrapping_add(crate::flight::fmul31(
            cos_speed,
            crate::flight::oracle_cos(object.yaw),
        ));
        arc_x = arc_x.wrapping_sub(crate::flight::fmul31(
            arc_radius,
            crate::flight::oracle_sin(object.yaw),
        ));
        arc_z = arc_z.wrapping_sub(crate::flight::fmul31(
            arc_radius,
            crate::flight::oracle_cos(object.yaw),
        ));

        object.vx = i64::from(arc_x.wrapping_sub(start_x));
        object.vz = i64::from(arc_z.wrapping_sub(start_z));
        object.x = i64::from(arc_x);
        object.z = i64::from(arc_z);
    }

    /// Build the discharge object for one NANU/SHAL naval shot. Mode 1 is
    /// the missile-family branch: NANU spawns the guided pop-up missile
    /// through constructor 004a846d with the hull pitch lane temporarily
    /// raised 16°, while SHAL's rear launcher still discharges a tracer
    /// round through 004a8ac5 - slewed by its own independent lane. Mode 0
    /// is the two-mount turret gun both ships share with the land GUN1
    /// tracer family.
    fn naval_weapon_spawn(
        &self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &GroundAiState,
        snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) -> Option<(crate::object::Object, Option<MissileState>)> {
        let weapon = ai_state.move_verb.weapon();
        let missile_mode = ai_state.fire_mode != 0;
        let bit = if missile_mode && weapon == GroundWeapon::Nanu {
            weapon_toggle::GROUND_MISSILES
        } else {
            weapon_toggle::CANNON
        };
        if let Some(side) = self.tuning_side_for_index(index, object.flags) {
            if self.tuning.group(side).weapon_disabled(bit) {
                return None;
            }
        }

        let airframe_attitude = cg_mission::TransformEntry {
            pitch: object.pitch,
            roll: object.roll,
            yaw: object.yaw,
        };
        let mut spawn_position = (object.x, object.z, object.alt);
        let record_key = object_key(index, object.generation);
        let registration = self
            .destruction
            .get(&record_key)
            .map(|destruction| &destruction.registration);

        if weapon == GroundWeapon::Nanu && missile_mode {
            // 0045908f..459142: alternating body-mount attachments 1/2 at
            // depth 1 through the interpolated helper; the constructor then
            // sees the hull attitude with the pitch lane raised 16°.
            if let Some(registration) = registration {
                let attachment_index = usize::from(ai_state.barrel_parity) + 1;
                if let Some(&attachment) = registration.body_attachments.get(attachment_index) {
                    let (delta_x, delta_z, delta_y) = cg_mission::attachment_displacement(
                        attachment,
                        PLAYER_OBJECT_SCALE,
                        &[airframe_attitude],
                        1,
                    );
                    spawn_position.0 = crate::object::object_position_add(spawn_position.0, i64::from(delta_x));
                    spawn_position.1 = crate::object::object_position_add(spawn_position.1, i64::from(delta_z));
                    spawn_position.2 = crate::object::object_position_add(spawn_position.2, i64::from(delta_y));
                }
            }
            let mut launcher = object.clone();
            launcher.pitch = launcher.pitch.wrapping_add(NANU_MISSILE_LAUNCH_PITCH as u32);
            let target_lock = ai_state
                .target
                .map(|target_id| target_id.index as i64)
                .unwrap_or(-1);
            let (projectile, guidance) = Self::guided_spawn(
                &launcher,
                spawn_position,
                WeaponSlot::Stingers,
                target_lock,
                index as i64,
                false,
                snapshot,
            );
            return Some((projectile, Some(guidance)));
        }

        // Tracer modes: the fire yaw lane is the actual turret yaw for the
        // gun and the independent launcher slew for SHAL mode 1. The NANU
        // prefix copies the actual turret yaw through the same lane at
        // discharge, so both reduce to one selection.
        let fire_yaw = if missile_mode {
            ai_state.launcher_slew_yaw
        } else {
            ai_state.actual_turret_yaw as i32
        };
        if let Some(registration) = registration {
            // Body-mount stage: both prefixes use the non-interpolated
            // 00428b71 helper at depth 1. SHAL indexes the mount table by
            // the fire-mode byte; NANU gun mode uses attachment 0.
            let body_attachment = usize::from(if weapon == GroundWeapon::Shal {
                ai_state.fire_mode
            } else {
                0
            });
            if let Some(&attachment) = registration.body_attachments.get(body_attachment) {
                let (delta_x, delta_z, delta_y) = geometry::spawn_mount_displacement(
                    attachment,
                    PLAYER_OBJECT_SCALE,
                    airframe_attitude.pitch,
                    airframe_attitude.roll,
                    airframe_attitude.yaw,
                );
                spawn_position.0 = crate::object::object_position_add(spawn_position.0, i64::from(delta_x));
                spawn_position.1 = crate::object::object_position_add(spawn_position.1, i64::from(delta_z));
                spawn_position.2 = crate::object::object_position_add(spawn_position.2, i64::from(delta_y));
            }
            if !missile_mode {
                // Gun mode adds the turret-mount stage at depth 2 through
                // stack [hull, {0,0,actual turret yaw}] - identical to the
                // land GUN1 family.
                if let Some(&attachment) = registration.turret_attachments.first() {
                    let stack = [
                        airframe_attitude,
                        cg_mission::TransformEntry {
                            pitch: 0,
                            roll: 0,
                            yaw: ai_state.actual_turret_yaw,
                        },
                    ];
                    let (delta_x, delta_z, delta_y) =
                        cg_mission::attachment_displacement(attachment, PLAYER_OBJECT_SCALE, &stack, 2);
                    spawn_position.0 = crate::object::object_position_add(spawn_position.0, i64::from(delta_x));
                    spawn_position.1 = crate::object::object_position_add(spawn_position.1, i64::from(delta_z));
                    spawn_position.2 = crate::object::object_position_add(spawn_position.2, i64::from(delta_y));
                }
            }
        }

        let aim_yaw = object.yaw.wrapping_add(fire_yaw as u32);
        let aim_pitch = (object.pitch as i32).wrapping_add(ai_state.actual_turret_pitch) as u32;
        let (impulse_x, impulse_z, impulse_y) = cg_mission::rotate_roll_pitch_yaw(
            0,
            -BULLET_IMPULSE,
            0,
            cg_mission::TransformEntry {
                pitch: aim_pitch,
                roll: object.roll,
                yaw: aim_yaw,
            },
        );
        // Both naval tracer modes share the GUN1-family constructor lanes:
        // flags 0x10, the tracer payload, and half the shooter's inertia.
        Some((
            crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Bullet,
                unit: None,
                x: spawn_position.0,
                z: spawn_position.1,
                alt: spawn_position.2,
                flags: object_flags::AIRBORNE,
                damage: 0,
                hull: BULLET_PAYLOAD,
                age: 0,
                vx: (object.vx >> 1) + i64::from(impulse_x),
                vz: (object.vz >> 1) + i64::from(impulse_z),
                vy: (object.vy >> 1) + i64::from(impulse_y),
                pitch: aim_pitch,
                yaw: aim_yaw,
                roll: object.roll,
                rotor: 0,
                blast_radius: 0,
                dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
            },
            None,
        ))
    }

    /// Build the discharge object for one accepted ground-turret shot.
    /// GUN1 uses the tracer constructor family; GUN2 uses the heavier
    /// direct-fire payload; GUN3 selects the dynamic Stinger-family missile
    /// or fixed rocket branch according to control bit 0x40.
    /// Weapon-family resolution for one discharge. NPC vehicles fire their
    /// move verb's helper with the mission control byte's GUN3 branch bit;
    /// player vehicles resolve the selected roster weapon entry instead,
    /// which is what makes composite multi-system loadouts possible on a
    /// single move verb (player-ground-vehicles spec §4.4).
    fn discharge_resolution(
        ai_state: &GroundAiState,
        player_discharge: Option<crate::vehicle::GroundDischargeKind>,
    ) -> (GroundWeapon, bool) {
        match player_discharge {
            Some(crate::vehicle::GroundDischargeKind::Gun1) => (GroundWeapon::Gun1, false),
            Some(crate::vehicle::GroundDischargeKind::Gun2) => (GroundWeapon::Gun2, false),
            Some(crate::vehicle::GroundDischargeKind::Gun3) => (GroundWeapon::Gun3, false),
            Some(crate::vehicle::GroundDischargeKind::Gun3Guided) => (GroundWeapon::Gun3, true),
            Some(crate::vehicle::GroundDischargeKind::Atgm) => (GroundWeapon::Gun3, true),
            None => (ai_state.move_verb.weapon(), ai_state.control & 64 == 0),
        }
    }

    /// Oracle ground-turret discharge position (FUN_0045a0e4 GUN1 /
    /// FUN_0045a443 GUN2 / FUN_0045a842 GUN3 tails): the launcher
    /// position plus two mount transforms. The part-0 mount table
    /// (type +0x30) attachment 0 rotates by hull attitude at depth 1 -
    /// GUN1/GUN4 through the non-interpolated 00428b71 helper,
    /// GUN2/GUN3 through 00425744 - and the turret mount table
    /// (type +0x34) attachment rotates at depth 2 through stack
    /// [hull, {0,0,actual turret yaw}]: the rail articulates in yaw
    /// only. GUN3 alternates turret attachment (parity & 1) + 2 after
    /// toggling its barrel byte; the other bodies index 0.
    /// Shared with the lock-on aim solution, which references its
    /// ballistic compensation to the true muzzle altitude rather than
    /// any collision-volume extent.
    pub(in crate::sim) fn ground_muzzle_position(
        &self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &GroundAiState,
        weapon: GroundWeapon,
    ) -> (i64, i64, i64) {
        let mut spawn_position = (object.x, object.z, object.alt);
        let record_key = object_key(index, object.generation);
        if let Some(registration) = self
            .destruction
            .get(&record_key)
            .map(|destruction| &destruction.registration)
        {
            let airframe_attitude = cg_mission::TransformEntry {
                pitch: object.pitch,
                roll: object.roll,
                yaw: object.yaw,
            };
            if let Some(&attachment) = registration.body_attachments.first() {
                let (delta_x, delta_z, delta_y) = if matches!(weapon, GroundWeapon::Gun2 | GroundWeapon::Gun3) {
                    cg_mission::attachment_displacement(attachment, PLAYER_OBJECT_SCALE, &[airframe_attitude], 1)
                } else {
                    geometry::spawn_mount_displacement(
                        attachment,
                        PLAYER_OBJECT_SCALE,
                        airframe_attitude.pitch,
                        airframe_attitude.roll,
                        airframe_attitude.yaw,
                    )
                };
                spawn_position.0 = crate::object::object_position_add(spawn_position.0, i64::from(delta_x));
                spawn_position.1 = crate::object::object_position_add(spawn_position.1, i64::from(delta_z));
                spawn_position.2 = crate::object::object_position_add(spawn_position.2, i64::from(delta_y));
            }
            let turret_attachment = if weapon == GroundWeapon::Gun3 {
                usize::from(!ai_state.barrel_parity) + 2
            } else {
                0
            };
            if let Some(&attachment) = registration.turret_attachments.get(turret_attachment) {
                let stack = [
                    airframe_attitude,
                    cg_mission::TransformEntry {
                        pitch: 0,
                        roll: 0,
                        yaw: ai_state.actual_turret_yaw,
                    },
                ];
                let (delta_x, delta_z, delta_y) =
                    cg_mission::attachment_displacement(attachment, PLAYER_OBJECT_SCALE, &stack, 2);
                spawn_position.0 = crate::object::object_position_add(spawn_position.0, i64::from(delta_x));
                spawn_position.1 = crate::object::object_position_add(spawn_position.1, i64::from(delta_z));
                spawn_position.2 = crate::object::object_position_add(spawn_position.2, i64::from(delta_y));
            }
            // Player-only barrel-tip chaining. The oracle NPC tails stop at
            // the turret attachment - acceptable at retail distances, but
            // visibly wrong in the chase view: the M109's rounds left the
            // off-center gun pivot instead of the barrel end 15ft ahead.
            // The player muzzle continues through the gun part exactly the
            // way the render assembly articulates it: the mount point
            // rotates at depth 3 through [hull, turret yaw, gun elevation].
            // A roster mount table wins when the weapon authors one
            // (multi-barrel mounts); otherwise the gun model's attachment 0
            // is the barrel tip the 3DO carries. NPCs keep the byte-exact
            // oracle chain so stock-mission ballistics are untouched.
            if self.is_player_slot(index) && !matches!(weapon, GroundWeapon::Gun3) {
                // The mount lookup keys on the weapon being resolved, NOT
                // the global selection: the fire-control solution always
                // references the Gun1 barrel, and keying on the selection
                // instead dropped non-gun selections (whose roster entries
                // carry no mounts) into the raw 3DO gun attachment - which
                // retail ships corrupt on several vehicles (the oracle
                // never consumed it), throwing the muzzle reference tens
                // of feet off and the lock-on aim with it.
                let discharge = match weapon {
                    GroundWeapon::Gun2 => crate::vehicle::GroundDischargeKind::Gun2,
                    _ => crate::vehicle::GroundDischargeKind::Gun1,
                };
                let roster_mounts = match self.player_platform {
                    crate::vehicle::PlayerPlatform::Ground(profile) => profile
                        .weapons
                        .iter()
                        .find(|entry| entry.discharge == discharge)
                        .map(|entry| entry.mounts),
                    crate::vehicle::PlayerPlatform::Aircraft(_) => None,
                };
                let mount = match roster_mounts {
                    Some(mounts) if !mounts.is_empty() => {
                        Some(mounts[usize::from(ai_state.mount_cursor) % mounts.len()])
                    }
                    _ => registration
                        .gun_attachments
                        .first()
                        .copied()
                        .filter(|attachment| {
                            // 16.16-fixed feet: the longest authored barrel
                            // tip is the M109's at 15ft. Anything past 25ft
                            // in any component is the corrupt filler retail
                            // ships in never-consumed gun-part attachment
                            // slots (e.g. TNGB_H3 reads -52ft vertical) -
                            // treat it as absent and keep the turret-mount
                            // endpoint rather than chaining into garbage.
                            const MAX_TIP_COMPONENT: i32 = 25 * 65_536;
                            attachment.iter().all(|component| component.abs() < MAX_TIP_COMPONENT)
                        }),
                };
                if let Some(mount) = mount {
                    let stack = [
                        airframe_attitude,
                        cg_mission::TransformEntry {
                            pitch: 0,
                            roll: 0,
                            yaw: ai_state.actual_turret_yaw,
                        },
                        cg_mission::TransformEntry {
                            pitch: ai_state.actual_turret_pitch as u32,
                            roll: 0,
                            yaw: 0,
                        },
                    ];
                    let (delta_x, delta_z, delta_y) =
                        cg_mission::attachment_displacement(mount, PLAYER_OBJECT_SCALE, &stack, 3);
                    spawn_position.0 = crate::object::object_position_add(spawn_position.0, i64::from(delta_x));
                    spawn_position.1 = crate::object::object_position_add(spawn_position.1, i64::from(delta_z));
                    spawn_position.2 = crate::object::object_position_add(spawn_position.2, i64::from(delta_y));
                }
            }
        }
        spawn_position
    }

    /// Turret-ring pivot position for one ground object: the hull centre
    /// plus the body mount and the turret mount at depth 2 in the
    /// [hull, turret yaw] transform stack - the first two links of the
    /// muzzle chain, without the barrel-tip extension. Presentation hosts
    /// mount the gunner-sight camera here so the eye stays fixed relative
    /// to the gun as the turret traverses. Read-only cosmetic helper: it
    /// never feeds back into simulation state.
    pub fn ground_turret_pivot_position(
        &self,
        id: crate::object::ObjectId,
    ) -> Option<(i64, i64, i64)> {
        let object = self.objects.get(id)?;
        let key = object_key(id.index, id.generation);
        let ai_state = self.ground_ai.get(&key)?;
        self.ground_turret_pivot_position_at(id, object, ai_state.actual_turret_yaw)
    }

    /// Pivot computation with the pose and turret yaw supplied by the
    /// caller. The authoritative variant above reads both from the stepped
    /// sim; networked clients call this form with the predicted ownship
    /// object and predicted articulation, because the local startup sim
    /// never steps and its player pose is frozen at spawn. Only the
    /// registration - static attachment data identical on every peer - is
    /// still sourced from the local sim.
    pub fn ground_turret_pivot_position_at(
        &self,
        id: crate::object::ObjectId,
        object: &crate::object::Object,
        actual_turret_yaw: u32,
    ) -> Option<(i64, i64, i64)> {
        let key = object_key(id.index, id.generation);
        let record_key = key;
        let registration = &self.destruction.get(&record_key)?.registration;
        let airframe_attitude = cg_mission::TransformEntry {
            pitch: object.pitch,
            roll: object.roll,
            yaw: object.yaw,
        };
        let mut position = (object.x, object.z, object.alt);
        if let Some(&attachment) = registration.body_attachments.first() {
            let (delta_x, delta_z, delta_y) = geometry::spawn_mount_displacement(
                attachment,
                PLAYER_OBJECT_SCALE,
                airframe_attitude.pitch,
                airframe_attitude.roll,
                airframe_attitude.yaw,
            );
            position.0 = crate::object::object_position_add(position.0, i64::from(delta_x));
            position.1 = crate::object::object_position_add(position.1, i64::from(delta_z));
            position.2 = crate::object::object_position_add(position.2, i64::from(delta_y));
        }
        if let Some(&attachment) = registration.turret_attachments.first() {
            let stack = [
                airframe_attitude,
                cg_mission::TransformEntry {
                    pitch: 0,
                    roll: 0,
                    yaw: actual_turret_yaw,
                },
            ];
            let (delta_x, delta_z, delta_y) =
                cg_mission::attachment_displacement(attachment, PLAYER_OBJECT_SCALE, &stack, 2);
            position.0 = crate::object::object_position_add(position.0, i64::from(delta_x));
            position.1 = crate::object::object_position_add(position.1, i64::from(delta_z));
            position.2 = crate::object::object_position_add(position.2, i64::from(delta_y));
        }
        // The camera-1 eye anchor is presentation-only roster data. The
        // forward offset slides the eye along the aim direction: in the
        // hull frame on turretless platforms (the windshield view moves to
        // the cab glass) and in the turret frame on turreted ones (the
        // gunner eye pushes forward past roofline clutter). The vertical
        // lift raises the eye above the pivot so the sight line clears the
        // turret roof or cab roof, defaulting to half the roster camera
        // height with a per-vehicle override for obstructed turrets. Both
        // rotate with the full attitude chain, so the eye stays glued to
        // the vehicle on slopes exactly like the bare pivot does.
        let (forward, lift) = match self.player_platform {
            crate::vehicle::PlayerPlatform::Ground(profile) => (
                profile.camera_forward,
                profile.camera_eye_lift.unwrap_or(profile.camera_height / 2),
            ),
            crate::vehicle::PlayerPlatform::Aircraft(_) => (0, 0),
        };
        if forward != 0 {
            let entries = [
                airframe_attitude,
                cg_mission::TransformEntry {
                    pitch: 0,
                    roll: 0,
                    yaw: actual_turret_yaw,
                },
            ];
            let depth = if registration.turret_attachments.is_empty() { 1 } else { 2 };
            let (delta_x, delta_z, delta_y) = cg_mission::rotate_transform_stack(
                0,
                -(forward as i32),
                0,
                &entries,
                depth,
            );
            position.0 = crate::object::object_position_add(position.0, i64::from(delta_x));
            position.1 = crate::object::object_position_add(position.1, i64::from(delta_z));
            position.2 = crate::object::object_position_add(position.2, i64::from(delta_y));
        }
        if lift != 0 {
            position.2 = crate::object::object_position_add(position.2, lift);
        }
        Some(position)
    }

    fn ground_weapon_spawn(
        &self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &GroundAiState,
        snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
        player_discharge: Option<crate::vehicle::GroundDischargeKind>,
        player_muzzle_velocity: Option<i32>,
        player_damage: Option<crate::vehicle::GroundWeaponDamage>,
    ) -> Option<(crate::object::Object, Option<MissileState>)> {
        let (weapon, guided_branch) = Self::discharge_resolution(ai_state, player_discharge);
        if weapon == GroundWeapon::None {
            return None;
        }
        // Weapon-category tuning suppresses fire at acceptance: GUN1/GUN2/
        // GUN4 direct-fire helpers share the cannon toggle; the GUN3
        // missile/rocket helper has its own category.
        let bit = if weapon == GroundWeapon::Gun3 {
            weapon_toggle::GROUND_MISSILES
        } else {
            weapon_toggle::CANNON
        };
        if let Some(side) = self.tuning_side_for_index(index, object.flags) {
            if self.tuning.group(side).weapon_disabled(bit) {
                return None;
            }
        }
        let spawn_position = self.ground_muzzle_position(index, object, ai_state, weapon);
        let aim_yaw = object.yaw.wrapping_add(ai_state.actual_turret_yaw);
        let mut aim_pitch = (object.pitch as i32).wrapping_add(ai_state.actual_turret_pitch) as u32;
        // Physical barrel direction: the player vehicle's gun mesh carries
        // its rest elevation baked into the mesh itself (the ZSU's barrels
        // are cranked roughly +25 degrees at zero joint), and the visual
        // barrel angle is joint + rest at all times. The bolt stream must
        // match the visual barrels at every elevation, so the player fire
        // direction adds the roster rest angle. NPC fire (player_discharge
        // None) keeps the byte-exact oracle aim - the oracle's own NPCs
        // live with the mismatch exactly as shipped.
        if player_discharge.is_some() {
            if let crate::vehicle::PlayerPlatform::Ground(profile) = self.player_platform {
                if let Some(turret) = profile.turret {
                    aim_pitch = aim_pitch.wrapping_add(turret.gun_rest_elevation as u32);
                }
            }
        }

        if weapon == GroundWeapon::Gun3 && guided_branch {
            let mut launcher = object.clone();
            launcher.yaw = aim_yaw;
            launcher.pitch = aim_pitch;
            // Beam riders launch on the barrel direction exactly: the scan
            // turn maintains the designator lanes as barrel-minus-hull
            // deltas, which would double-count against the composite aim
            // attitude cloned above. Zero them for the spawn attitude; the
            // in-flight beam reads the live lanes every even tick.
            launcher.dynamics.beam_pitch_offset = 0;
            launcher.dynamics.beam_yaw_offset = 0;
            let target_lock = ai_state
                .target
                .map(|target_id| target_id.index as i64)
                .unwrap_or(-1);
            // The player's roster discharge selects the missile family and
            // guidance law. Hellfires are beam-riding SACLOS ATGMs: no
            // target link is captured, no lock is required, and the round
            // rides the barrel sightline - the turret lock-on baseline is
            // what supplies terminal tracking on a held lock, exactly like
            // the real TOW/Konkurs gunner keeping the sight on target.
            // Everything else is the fire-and-forget Stinger branch. NPC
            // ground launchers keep the oracle's Stinger-family behavior.
            let beam_rider = matches!(
                player_discharge,
                Some(crate::vehicle::GroundDischargeKind::Atgm)
            );
            let missile_class = if beam_rider {
                WeaponSlot::Hellfires
            } else {
                WeaponSlot::Stingers
            };
            let (mut projectile, guidance) = Self::guided_spawn(
                &launcher,
                spawn_position,
                missile_class,
                target_lock,
                index as i64,
                beam_rider,
                snapshot,
            );
            if let Some(damage) = player_damage {
                projectile.hull = damage.ground;
            }
            return Some((projectile, Some(guidance)));
        }

        if weapon == GroundWeapon::Gun3 {
            let mut rocket_yaw = aim_yaw;
            let mut rocket_pitch = aim_pitch;
            if player_discharge.is_some() {
                // The rocket's pitch/yaw are not cosmetic: the projectile
                // tick integrates thrust along them, so the Euler addition
                // above would steer the round around the world axes for its
                // entire flight whenever the hull sits on a slope. Player
                // fire extracts the true Euler angles of the hull-frame
                // composition - the same transform stack the bolt impulse
                // uses - through the deterministic oracle bearing/elevation
                // primitives, so the thrust line matches the barrel on any
                // attitude. NPC fire keeps the byte-exact oracle angles.
                let rest = match self.player_platform {
                    crate::vehicle::PlayerPlatform::Ground(profile) => {
                        profile.turret.map(|turret| turret.gun_rest_elevation).unwrap_or(0)
                    }
                    crate::vehicle::PlayerPlatform::Aircraft(_) => 0,
                };
                let (dx, dz, dy) = cg_mission::rotate_transform_stack(
                    0,
                    -0x2000_0000,
                    0,
                    &[
                        cg_mission::TransformEntry {
                            pitch: object.pitch,
                            roll: object.roll,
                            yaw: object.yaw,
                        },
                        cg_mission::TransformEntry {
                            pitch: 0,
                            roll: 0,
                            yaw: ai_state.actual_turret_yaw,
                        },
                        cg_mission::TransformEntry {
                            pitch: ai_state.actual_turret_pitch.wrapping_add(rest) as u32,
                            roll: 0,
                            yaw: 0,
                        },
                    ],
                    3,
                );
                rocket_yaw = super::bearing32(i64::from(dx), i64::from(dz));
                let horiz = super::octagonal_hdist(i64::from(dx), i64::from(dz));
                let (elevation, _) = super::elevation32(i64::from(dy), horiz);
                rocket_pitch = elevation as u32;
            }
            return Some((
                crate::object::Object {
                    generation: 0,
                    alive: true,
                    behavior: crate::object::Behavior::Projectile,
                    unit: None,
                    x: spawn_position.0,
                    z: spawn_position.1,
                    alt: spawn_position.2,
                    flags: object_flags::AIRBORNE,
                    damage: 0,
                    hull: player_damage.map(|damage| damage.ground).unwrap_or(15),
                    age: 0,
                    vx: object.vx,
                    vz: object.vz,
                    vy: object.vy,
                    pitch: rocket_pitch,
                    yaw: rocket_yaw,
                    roll: object.roll,
                    rotor: 0,
                    blast_radius: 0,
                    dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
                },
                None,
            ));
        }

        // Oracle ctor 004a9e65 (GUN2 discharge, projectile type record
        // 7): flags byte = record +0xad (=5), 0x46cd80 hit lane = 0x33,
        // and the velocity is the rotated -0xd5552 impulse plus the
        // shooter's full 0x496d80-family inertia lanes. The GUN1/GUN4
        // tracer family keeps flags 0x10 and half the shooter inertia.
        // Player fire substitutes the roster entry's own muzzle velocity
        // for the universal oracle impulse; NPC fire passes None and
        // keeps the byte-exact 600 ft/s.
        let (flags, hit_points, inertia_shift) = if weapon == GroundWeapon::Gun2 {
            (object_flags::VALID | object_flags::ORDNANCE, 51, 0)
        } else {
            (object_flags::AIRBORNE, BULLET_PAYLOAD, 1)
        };
        let hit_points = player_damage.map(|damage| damage.ground).unwrap_or(hit_points);
        let impulse = player_muzzle_velocity.unwrap_or(BULLET_IMPULSE);
        let (impulse_x, impulse_z, impulse_y) = if player_discharge.is_some() {
            // Player fire composes the barrel direction through the true
            // transform stack - hull attitude first, then turret traverse,
            // then gun elevation - instead of the oracle's Euler addition.
            // The addition is only correct near level ground: with the hull
            // rolled on a slope it slews the aim around the WORLD up axis,
            // so the strike point walks vertically/horizontally in the
            // ground frame no matter how the driver corrects. The stacked
            // rotation keeps the turret working in the hull frame on any
            // attitude, which is what the visual barrel assembly already
            // articulates. NPC fire keeps the byte-exact oracle math.
            let rest = match self.player_platform {
                crate::vehicle::PlayerPlatform::Ground(profile) => {
                    profile.turret.map(|turret| turret.gun_rest_elevation).unwrap_or(0)
                }
                crate::vehicle::PlayerPlatform::Aircraft(_) => 0,
            };
            cg_mission::rotate_transform_stack(
                0,
                -impulse,
                0,
                &[
                    cg_mission::TransformEntry {
                        pitch: object.pitch,
                        roll: object.roll,
                        yaw: object.yaw,
                    },
                    cg_mission::TransformEntry {
                        pitch: 0,
                        roll: 0,
                        yaw: ai_state.actual_turret_yaw,
                    },
                    cg_mission::TransformEntry {
                        pitch: ai_state.actual_turret_pitch.wrapping_add(rest) as u32,
                        roll: 0,
                        yaw: 0,
                    },
                ],
                3,
            )
        } else {
            cg_mission::rotate_roll_pitch_yaw(
                0,
                -impulse,
                0,
                cg_mission::TransformEntry {
                    pitch: aim_pitch,
                    roll: object.roll,
                    yaw: aim_yaw,
                },
            )
        };
        Some((
            crate::object::Object {
                generation: 0,
                alive: true,
                behavior: crate::object::Behavior::Bullet,
                unit: None,
                x: spawn_position.0,
                z: spawn_position.1,
                alt: spawn_position.2,
                flags,
                damage: 0,
                hull: hit_points,
                age: 0,
                vx: (object.vx >> inertia_shift) + i64::from(impulse_x),
                vz: (object.vz >> inertia_shift) + i64::from(impulse_z),
                vy: (object.vy >> inertia_shift) + i64::from(impulse_y),
                pitch: aim_pitch,
                yaw: aim_yaw,
                roll: object.roll,
                rotor: 0,
                blast_radius: 0,
                dynamics: crate::helicopter_dynamics::HelicopterDynamics::default(),
            },
            None,
        ))
    }

    /// Composite ground-vehicle tick: weapon/turret helper first, chassis
    /// second, matching the 11-byte oracle tick-entry stubs. Objects are
    /// cloned and written back so scanning/terrain services can borrow the
    /// sim without aliasing the arena slot.
    pub(super) fn update_ground_ai(
        &mut self,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
        freeze_to_dynamic_slots: bool,
    ) {
        if self.ground_ai.is_empty() {
            return;
        }
        // Player-slot vehicles are driven by their own scan turn
        // (`run_player_ground_scan_turn`) ahead of this batch, exactly
        // like player helicopters are excluded from the NPC aircraft
        // pass. Legacy missions never bind a player slot to a Vehicle
        // behavior, so the filter is inert for stock digests.
        let candidates: Vec<(u32, u32)> = self
            .objects
            .iter_indexed()
            .filter(|(index, object)| {
                object.behavior == crate::object::Behavior::Vehicle
                    && (!freeze_to_dynamic_slots || *index < 10)
                    && !self.is_player_slot(*index)
            })
            .map(|(index, object)| (index, object.generation))
            .collect();
        let mut spawns = Vec::new();
        for (index, generation) in candidates {
            let record_key = object_key(index, generation);
            let Some(mut ai_state) = self.ground_ai.get(&record_key).copied() else {
                continue;
            };
            let Some(mut object) = self.objects.get_mut_index(index).cloned() else {
                self.ground_ai.remove(&record_key);
                continue;
            };
            if object.generation != generation {
                self.ground_ai.remove(&record_key);
                continue;
            }
            if !object.has_live_flags_byte() || object.hull <= 0 {
                continue;
            }
            let observer_id = ObjectId { index, generation };
            let weapon = ai_state.move_verb.weapon();
            let phase = self.ground_phase_tick(index);
            if weapon != GroundWeapon::None {
                // The aiming quantum is every 16 ticks. A missing, invalid,
                // or LOS-blocked target immediately invokes the threat scanner;
                // a 512-tick-aligned quantum invokes it even while the current
                // target is valid. Scan ticks jump straight to the servo/fire
                // tail and do not recompute aim or write a fire request.
                if phase & 15 == 0 {
                    let target_valid = ai_state
                        .target
                        .map(|target| self.ground_target_currently_valid(index, target))
                        .unwrap_or(false);
                    if !target_valid || phase & 511 == 0 {
                        self.ground_apply_threat_scan(observer_id, &object, &mut ai_state);
                    } else if let Some(target) = ai_state.target {
                        if let Some(target_object) = self.objects.get(target) {
                            // Oracle ordering is significant: first test the
                            // previous quantum's desired yaw against the servo,
                            // write the fire request, and only then replace the
                            // desired angles from current target geometry.
                            let yaw_error = (ai_state.desired_turret_yaw as i32)
                                .wrapping_sub(ai_state.actual_turret_yaw as i32);
                            let control_gate = |extra_phase_bits: u32| {
                                ai_state.control & 16 == 0 || phase & extra_phase_bits == 0
                            };
                            match weapon {
                                GroundWeapon::Nanu => {
                                    // 00458e6f..458ef9: the ±40° bow-arc test
                                    // on the stale desired yaw selects mode 1
                                    // missiles at a 32-tick cadence; outside
                                    // the arc the aimed-turret comparison
                                    // selects mode 0 guns. Both branches pass
                                    // control bit 0x10/phase gates.
                                    if pseudoabs32(ai_state.desired_turret_yaw as i32) <= NANU_MISSILE_ARC {
                                        if phase & 31 == 0 && control_gate(64) {
                                            ai_state.fire_mode = 1;
                                            ai_state.fire_request = 1;
                                        }
                                    } else if pseudoabs32(yaw_error) <= TURRET_FIRE_YAW_TOLERANCE as u32
                                        && control_gate(32)
                                    {
                                        ai_state.fire_mode = 0;
                                        ai_state.fire_request = 1;
                                    }
                                }
                                GroundWeapon::Shal => {
                                    // 0043acf4..43ad89: inside the ±160° bow
                                    // arc the aimed-turret comparison arms
                                    // mode 0 guns; the rear wedge outside it
                                    // compares against the launcher slew lane
                                    // and arms mode 1.
                                    let rear_wedge = pseudoabs32(ai_state.desired_turret_yaw as i32) >= SHAL_GUN_ARC;
                                    let servo_error = if rear_wedge {
                                        (ai_state.desired_turret_yaw as i32)
                                            .wrapping_sub(ai_state.launcher_slew_yaw)
                                    } else {
                                        yaw_error
                                    };
                                    if pseudoabs32(servo_error) <= TURRET_FIRE_YAW_TOLERANCE as u32
                                        && control_gate(32)
                                    {
                                        ai_state.fire_mode = u8::from(rear_wedge);
                                        ai_state.fire_request = 1;
                                    }
                                }
                                _ => {
                                    // Oracle cadence is per aim body, not per chassis
                                    // verb: GUN2 (0x45a443) and GUN3 (0x45a842) share
                                    // the 0x30/0xe0 family; GUN1 (0x45a0e4) and GUN4
                                    // (0x45abe2) use the 0x20 window. TANK/WTNK wrap
                                    // the GUN2 aim body, TNK2/WMSL wrap GUN3.
                                    let cadence_open = if matches!(
                                        weapon,
                                        GroundWeapon::Gun2 | GroundWeapon::Gun3
                                    ) {
                                        phase & 48 == 0 && control_gate(224)
                                    } else {
                                        control_gate(32)
                                    };
                                    if pseudoabs32(yaw_error) <= TURRET_FIRE_YAW_TOLERANCE as u32
                                        && cadence_open
                                    {
                                        ai_state.fire_request = 1;
                                    }
                                }
                            }

                            let delta_x = wrapped_position_delta(target_object.x - object.x);
                            let delta_z = wrapped_position_delta(target_object.z - object.z);
                            let bearing = bearing32(delta_x, delta_z);
                            ai_state.desired_turret_yaw = bearing.wrapping_sub(object.yaw);

                            let horizontal_distance = octagonal_hdist(delta_x, delta_z);
                            // Oracle turret solution: aim point is target
                            // centre altitude plus the template +0x94 vertical
                            // centre; muzzle is observer alt + template +0x9c
                            // upper extent. GUN1/GUN2/GUN4 aim bodies carry the
                            // ballistic-drop lead ((t²+t)·gravity·-3)>>4 for
                            // t = range/0xd5552; GUN3's body (0x45a842 -
                            // WMSL/TNK2/standalone GUN3) has no lead - the
                            // flat-trajectory autocannons (BMP-2/M3) do not
                            // lead for drop (byte-witnessed at t12922/12938/
                            // 12954 vs slot 26's 7cd80 lane).
                            let observer_upper =
                                self.collision_profile_at(index, &object).upper_extent;
                            let target_centre = self
                                .collision_profile_at(target.index, target_object)
                                .vertical_center();
                            let ballistic = if weapon == GroundWeapon::Gun3 {
                                0
                            } else {
                                let flight_ticks =
                                    horizontal_distance / i64::from(ordnance::BULLET_IMPULSE);
                                ((flight_ticks * flight_ticks + flight_ticks)
                                    * ORACLE_GRAVITY
                                    * -3)
                                    >> 4
                            };
                            let delta_y = i64::from(position_delta32(
                                target_object.alt + target_centre,
                                object.alt + observer_upper,
                            )) + ballistic;
                            let (elevation, _) = elevation32(delta_y, horizontal_distance);
                            // The upper clamp is per aim body: GUN2's body
                            // (0x45a443) stops at 0x238e38c0 while GUN1/GUN3/
                            // GUN4 share the 0x2aaaaa80 endpoint (GUN3's body
                            // at disasm 0x45a97f, byte-witnessed).
                            let upper_clamp = if weapon == GroundWeapon::Gun2 {
                                TURRET_ELEVATION_UPPER_GUN2
                            } else {
                                TURRET_ELEVATION_UPPER_GUN1
                            };
                            ai_state.desired_turret_pitch = elevation
                                .wrapping_sub(object.pitch as i32)
                                .clamp(TURRET_ELEVATION_LOWER, upper_clamp);
                        }
                    }
                }

                // Turret servos run every tick between aiming quanta. Control
                // bit 0x02 selects the oracle's fast traverse rate.
                let rate = if ai_state.control & 2 != 0 {
                    TURRET_FAST_RATE
                } else {
                    TURRET_SLOW_RATE
                };
                let rate = if weapon == GroundWeapon::Shal {
                    if ai_state.control & 2 != 0 { SHAL_TURRET_FAST_RATE } else { SHAL_TURRET_SLOW_RATE }
                } else {
                    rate
                };
                ai_state.actual_turret_yaw = chase_gun_servo(
                    ai_state.actual_turret_yaw as i32,
                    ai_state.desired_turret_yaw as i32,
                    TURRET_SERVO_DEADBAND,
                    rate,
                ) as u32;
                ai_state.actual_turret_pitch = chase_gun_servo(
                    ai_state.actual_turret_pitch,
                    ai_state.desired_turret_pitch,
                    TURRET_SERVO_DEADBAND,
                    rate,
                );
                if weapon == GroundWeapon::Shal {
                    // 0043aec7..43af01: the missile-launcher slew lane chases
                    // the same desired yaw at twice the turret rate.
                    ai_state.launcher_slew_yaw = chase_gun_servo(
                        ai_state.launcher_slew_yaw,
                        ai_state.desired_turret_yaw as i32,
                        TURRET_SERVO_DEADBAND,
                        rate.wrapping_mul(2),
                    );
                }

                if phase & 1 == 0 {
                    if weapon == GroundWeapon::Shal {
                        // 0043af0e..43af3c: the SHAL secondary byte is not a
                        // recoil countdown - it cycles 0..4 upward every four
                        // ticks (the barrel-cycle lane); only the primary
                        // decrements.
                        if phase & 3 == 0 {
                            ai_state.recoil_secondary = ai_state.recoil_secondary.wrapping_add(1);
                            if ai_state.recoil_secondary > 4 {
                                ai_state.recoil_secondary = 0;
                            }
                        }
                        ai_state.recoil_primary = ai_state.recoil_primary.saturating_sub(1);
                    } else {
                        ai_state.recoil_primary = ai_state.recoil_primary.saturating_sub(1);
                        ai_state.recoil_secondary = ai_state.recoil_secondary.saturating_sub(1);
                    }
                }
                // GUN1/GUN4 consume requests on the object-phased 8-tick
                // tail. GUN2/GUN3 (the TANK/TNK2-family aim bodies) use the
                // 32-tick consumer at 0x45a672/0x45aa4e; their extra
                // 0x30/0xe0 gates belong to request writing above.
                let discharge_quantum = if matches!(
                    weapon,
                    GroundWeapon::Gun2 | GroundWeapon::Gun3
                ) {
                    phase & 31 == 0
                } else {
                    phase & 7 == 0
                };
                if discharge_quantum && ai_state.fire_request != 0 {
                    ai_state.fire_request = ai_state.fire_request.saturating_sub(1);
                    if matches!(weapon, GroundWeapon::Nanu | GroundWeapon::Shal) {
                        // The naval prefixes toggle the barrel byte before
                        // the mount lookup, unlike the land GUN family.
                        ai_state.barrel_parity = !ai_state.barrel_parity;
                        let missile_mode = ai_state.fire_mode != 0;
                        if let Some((projectile, missile_guidance)) =
                            self.naval_weapon_spawn(index, &object, &ai_state, collision_snapshot)
                        {
                            if missile_mode {
                                if weapon == GroundWeapon::Nanu {
                                    // 00459147: the NANU missile discharge
                                    // ends in an immediate threat rescan -
                                    // the launcher re-evaluates targets after
                                    // every pop-up launch.
                                    let scan_observer = object.clone();
                                    self.ground_apply_threat_scan(observer_id, &scan_observer, &mut ai_state);
                                }
                            } else if weapon == GroundWeapon::Nanu {
                                // NANU gun recoil alternates by post-toggle
                                // parity like the land family.
                                if ai_state.barrel_parity {
                                    ai_state.recoil_primary = 4;
                                } else {
                                    ai_state.recoil_secondary = 4;
                                }
                            } else {
                                // SHAL gun mode always charges the primary
                                // recoil byte; its missile mode writes none.
                                ai_state.recoil_primary = 4;
                            }
                            if !missile_mode {
                                if let Some(spec) = ground_direct_fire_sound(weapon) {
                                    self.positional_sound_events.push(PositionalSoundEvent {
                                        spec,
                                        x: projectile.x,
                                        z: projectile.z,
                                        alt: projectile.alt,
                                        source: None,
                                    });
                                }
                            }
                            spawns.push((index, projectile, missile_guidance));
                        }
                    } else if let Some((projectile, missile_guidance)) =
                        self.ground_weapon_spawn(index, &object, &ai_state, collision_snapshot, None, None, None)
                    {
                        ai_state.barrel_parity = !ai_state.barrel_parity;
                        if ai_state.barrel_parity {
                            ai_state.recoil_primary = 4;
                        } else {
                            ai_state.recoil_secondary = 4;
                        }
                        if let Some(spec) = ground_direct_fire_sound(weapon) {
                            self.positional_sound_events.push(PositionalSoundEvent {
                                spec,
                                x: projectile.x,
                                z: projectile.z,
                                alt: projectile.alt,
                                source: None,
                            });
                        }
                        spawns.push((index, projectile, missile_guidance));
                    }
                }
            }

            // Chassis bodies own the death transition; live movement begins
            // with the 32-tick route controller, applies proximity avoidance,
            // then integrates the selected wheeled/tracked model. The
            // standalone GUN1-4 emplacement ticks have no chassis stage at
            // all - each returns directly from the weapon tail - so route
            // control, avoidance, and integration are all skipped for them.
            if !ai_state.move_verb.is_emplacement() {
                self.update_ground_route_control(index, &object, &mut ai_state);
                // The naval chassis body has no 0044ff83 obstacle scan -
                // ships steer routes and slopes only.
                if ai_state.route != 0
                    && phase & 31 == 0
                    && !ai_state.move_verb.naval()
                {
                    self.apply_ground_obstacle_avoidance(index, &object, &mut ai_state);
                }
                self.integrate_ground_vehicle(index, &mut object, &mut ai_state);
            }

            if let Some(object_slot) = self.objects.get_mut_index(index) {
                *object_slot = object;
            }
            self.ground_ai.insert(record_key, ai_state);
        }

        for (owner, projectile, missile_guidance) in spawns {
            let constructor_behavior = projectile.behavior;
            let Some(projectile_id) = self.objects.try_spawn(projectile) else {
                continue;
            };
            if matches!(
                constructor_behavior,
                crate::object::Behavior::Projectile
                    | crate::object::Behavior::Hellfire
                    | crate::object::Behavior::Stinger
            ) {
                self.object_sound_loops.insert(
                    object_key(projectile_id.index, projectile_id.generation),
                    MISSILE_OBJECT_SOUND_LOOP,
                );
            }
            self.ordnance_owners.insert(
                object_key(projectile_id.index, projectile_id.generation),
                owner,
            );
            if let Some(guidance) = missile_guidance {
                self.missile_states.insert(projectile_id.index, guidance);
                // Constructor 004a846d writes DAT_00492d80 = 0 - the
                // flipbook-frame lane resets, residue does not survive.
                self.effect_frame_lane.insert(projectile_id.index, 0);
            }
        }
    }

    /// Player ground vehicle scan turn (player-ground-vehicles spec §4.1):
    /// the platform-branched counterpart of the caseD player path, invoked
    /// from `run_player_object_scan_turn` at the player object's ascending
    /// scan position. Ordering mirrors the NPC composite tick - turret aim
    /// and weapon discharge first, chassis integration second - except the
    /// threat scan, route control, and avoidance stages are replaced by
    /// manual control per the spec's reuse table. Deterministic integer
    /// math only; every constant comes from the compile-time roster
    /// profile, so all peers agree by construction.
    pub(in crate::sim) fn run_player_ground_scan_turn(
        &mut self,
        player_id: ObjectId,
        inputs: &SimInputs,
        oracle_input: Option<crate::replay::OracleControlFrame>,
        trigger_events: u32,
        trigger_held: bool,
        collision_snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) {
        let index = player_id.index;
        let Some(mut object) = self.objects.get_index(index).cloned() else {
            return;
        };
        // Dead player vehicles are owned by the authentic ground death
        // transition in the destruction pass, exactly like NPC wrecks.
        if !object.has_live_flags_byte() || object.hull <= 0 {
            self.object_sound_loops
                .remove(&object_key(index, object.generation));
            return;
        }
        let Some(profile) = self.player_platform.ground() else {
            return;
        };
        let record_key = object_key(index, object.generation);
        let Some(mut ai_state) = self.ground_ai.get(&record_key).copied() else {
            return;
        };
        // Input source priority: the packed per-tick frame first (lockstep
        // multiplayer and replay, where every peer decodes identical
        // bytes), then the merged generation latch, then the semantic
        // host sample - the single-player channel, which never packs.
        let input = oracle_input
            .map(|frame| frame.ground_control_input())
            .or_else(|| {
                self.oracle_control_record
                    .map(|record| record.ground_control_input())
            })
            .unwrap_or(inputs.ground);
        let mut player_ground = self.player_ground.get(&record_key).copied().unwrap_or_default();

        // ---- Manual turret (spec §2.2 trim-over-lock-on state machine).
        if let Some(turret) = profile.turret {
            // The lock must still resolve to a live object; a stale id is
            // a break. Target change/break zeroes the trim because the
            // trim belongs to the previous baseline.
            let lock = self
                .current_target
                .filter(|target| self.objects.get(*target).is_some_and(|target_object| target_object.alive));
            if lock != player_ground.last_lock {
                player_ground.trim_yaw = 0;
                player_ground.trim_pitch = 0;
                player_ground.last_lock = lock;
            }
            if input.recenter_turret {
                player_ground.trim_yaw = 0;
                player_ground.trim_pitch = 0;
            }
            // Manual input writes the persistent trim while locked, or the
            // manual command directly while unlocked. Rate scaling is the
            // profile trim rate at full ±1020 deflection.
            let yaw_delta = i64::from(input.turret_yaw) * i64::from(turret.yaw_trim_rate) / 1020;
            let pitch_delta = i64::from(input.turret_pitch) * i64::from(turret.pitch_trim_rate) / 1020;
            if let Some(target_id) = lock {
                player_ground.trim_yaw = player_ground.trim_yaw.wrapping_add(yaw_delta as i32);
                player_ground.trim_pitch = player_ground.trim_pitch.wrapping_add(pitch_delta as i32);
                if let Some(target_object) = self.objects.get(target_id) {
                    // Baseline aim solution in the stock hull-relative
                    // convention: bearing minus hull yaw, elevation with
                    // the GUN1/GUN2-family ballistic drop lead. The
                    // shooter-side height reference is the true muzzle
                    // altitude from the mount-transform chain, NOT the
                    // collision profile's upper extent: the hull top sits
                    // feet above the barrel, and at cannon range every
                    // foot of reference error cancels a foot of the drop
                    // compensation - referencing the hull top fires the
                    // arc into the ground short of the target.
                    let base_dx = wrapped_position_delta(target_object.x - object.x);
                    let base_dz = wrapped_position_delta(target_object.z - object.z);
                    let muzzle = self.ground_muzzle_position(index, &object, &ai_state, GroundWeapon::Gun1);
                    let target_centre = self
                        .collision_profile_at(target_id.index, target_object)
                        .vertical_center();
                    // Flight-time estimate keyed to the round actually
                    // being fired: the selected entry's roster muzzle
                    // velocity when it is a direct-fire gun, otherwise the
                    // vehicle's first gun entry (missile carriers still
                    // need a sane turret solution while their guided
                    // ordnance is selected). Fast flat-shooting guns lead
                    // less; slow howitzer shells lead more - the same lane
                    // feeds the discharge impulse, so aim and fire can
                    // never disagree.
                    let gun_discharge = |entry: &crate::vehicle::GroundWeaponProfile| {
                        matches!(
                            entry.discharge,
                            crate::vehicle::GroundDischargeKind::Gun1
                                | crate::vehicle::GroundDischargeKind::Gun2
                        )
                    };
                    let solution_velocity = profile
                        .weapons
                        .iter()
                        .find(|entry| entry.slot == self.selected_weapon && gun_discharge(entry))
                        .or_else(|| profile.weapons.iter().find(|entry| gun_discharge(entry)))
                        .map(|entry| i64::from(entry.muzzle_velocity))
                        .unwrap_or(i64::from(ordnance::BULLET_IMPULSE));
                    let mut delta_x = base_dx;
                    let mut delta_z = base_dz;
                    let mut horizontal_distance = octagonal_hdist(delta_x, delta_z);
                    let mut flight_ticks = horizontal_distance / solution_velocity;
                    let mut vertical_lead = 0i64;
                    // Gun-only corrections. The ballistic drop lead and the
                    // target-motion lead belong to direct-fire gunnery: a
                    // thrusting rocket covers the same distance in a
                    // fraction of the time and guided ordnance corrects in
                    // flight, so selecting Rockets/Stingers/Hellfires must
                    // not swing the turret up by the cannon's lob angle -
                    // at cannon range that error reads as the lock holding
                    // way over the target. Non-gun selections aim flat at
                    // the target's current position.
                    let gun_selected = profile
                        .weapons
                        .iter()
                        .any(|entry| entry.slot == self.selected_weapon && gun_discharge(entry));
                    // Enhanced-cannon target lead, mirroring the helicopter
                    // fire-control solution: cannon rounds inherit the
                    // launcher velocity at construction (half for the
                    // GUN1 tracer family, the full lane for GUN2 heavy
                    // shells), so the intercept correction uses target
                    // velocity relative to that inherited term. The first
                    // stock-range time estimate produces a lead point, then
                    // two deterministic refinements re-estimate range and
                    // time to the lead point.
                    if self.enhanced_cannon && gun_selected {
                        let cannon_shift = profile
                            .weapons
                            .iter()
                            .find(|entry| entry.slot == WeaponSlot::Cannon)
                            .map(|entry| match entry.discharge {
                                crate::vehicle::GroundDischargeKind::Gun2 => 0,
                                _ => 1,
                            })
                            .unwrap_or(1);
                        let relative_vx = target_object.vx - (object.vx >> cannon_shift);
                        let relative_vz = target_object.vz - (object.vz >> cannon_shift);
                        let relative_vy = target_object.vy - (object.vy >> cannon_shift);
                        delta_x += relative_vx * flight_ticks;
                        delta_z += relative_vz * flight_ticks;
                        horizontal_distance = octagonal_hdist(delta_x, delta_z);
                        flight_ticks = horizontal_distance / solution_velocity;
                        delta_x = base_dx + relative_vx * flight_ticks;
                        delta_z = base_dz + relative_vz * flight_ticks;
                        horizontal_distance = octagonal_hdist(delta_x, delta_z);
                        flight_ticks = horizontal_distance / solution_velocity;
                        vertical_lead = relative_vy * flight_ticks;
                    }
                    let ballistic = if gun_selected {
                        ((flight_ticks * flight_ticks + flight_ticks) * ORACLE_GRAVITY * -3) >> 4
                    } else {
                        0
                    };
                    let delta_y = i64::from(position_delta32(
                        target_object.alt + target_centre,
                        muzzle.2,
                    )) + ballistic + vertical_lead;
                    // Hull-frame aim solution. The oracle's Euler
                    // subtraction (world bearing minus hull yaw, world
                    // elevation minus hull pitch) is correct only for a
                    // level hull: rolled or pitched on a slope the turret
                    // angles that put the barrel on the target are NOT the
                    // world angles minus the hull angles, because the
                    // turret rotates about the hull's deck normal rather
                    // than the world up axis. The correct solution rotates
                    // the world-space target direction into the hull frame
                    // through the transpose of the hull attitude and reads
                    // the bearing/elevation there - dead-level identical to
                    // the old math, correct on any attitude. The vector is
                    // pre-scaled into i32 rotation range; only its
                    // direction matters, so the uniform shift loses nothing.
                    let magnitude = delta_x
                        .abs()
                        .max(delta_z.abs())
                        .max(delta_y.abs())
                        .max(1);
                    let shift = (64 - magnitude.leading_zeros() as i64 - 25).max(0);
                    let scaled = [
                        (delta_x >> shift) as i32,
                        (delta_z >> shift) as i32,
                        (delta_y >> shift) as i32,
                    ];
                    let hull_frame = cg_mission::inverse_rotate_vector(
                        scaled,
                        cg_mission::RotationTrig::for_entry(cg_mission::TransformEntry {
                            pitch: object.pitch,
                            roll: object.roll,
                            yaw: object.yaw,
                        }),
                    );
                    let hull_bearing = bearing32(i64::from(hull_frame[0]), i64::from(hull_frame[1]));
                    let hull_horiz = octagonal_hdist(i64::from(hull_frame[0]), i64::from(hull_frame[1]));
                    let (hull_elevation, _) = elevation32(i64::from(hull_frame[2]), hull_horiz);
                    let baseline_yaw = hull_bearing as i32;
                    // The solution is the physical barrel direction the
                    // bolts must take; the joint lane sits the mesh rest
                    // elevation below it, so the barrels visually track the
                    // same solution the rounds fly.
                    let baseline_pitch = hull_elevation
                        .wrapping_sub(turret.gun_rest_elevation);
                    let mut commanded_yaw = baseline_yaw.wrapping_add(player_ground.trim_yaw);
                    if let (Some(min), Some(max)) = (turret.yaw_min, turret.yaw_max) {
                        commanded_yaw = commanded_yaw.clamp(min, max);
                    }
                    ai_state.desired_turret_yaw = commanded_yaw as u32;
                    ai_state.desired_turret_pitch = baseline_pitch
                        .wrapping_add(player_ground.trim_pitch)
                        .clamp(turret.joint_pitch_min(commanded_yaw), turret.joint_pitch_max());
                }
            } else {
                // No lock: the desired lanes ARE the manual command. The
                // integration is the shared free function so client-side
                // prediction slews the turret bit-exactly.
                player_ground_manual_turret_tick(
                    &mut ai_state,
                    &turret,
                    yaw_delta as i32,
                    pitch_delta as i32,
                    input.recenter_turret,
                );
            }
            // The servo chase is shared with the NPC path: the actual
            // turret always tracks the commanded angles at the vehicle's
            // traverse rate - no instant aiming (spec §2.2).
            player_ground_turret_servo_chase(&mut ai_state, &turret);
        }

        // ---- Manual drive lanes. The integration is the shared free
        // function so client-side multiplayer prediction reproduces the
        // speed/steering servos bit-exactly; the reverse-inversion
        // hysteresis rationale lives on the shared implementation.
        player_ground_drive_lanes_tick(
            &mut ai_state,
            &mut player_ground.reverse_inverted,
            &profile,
            input,
        );

        // ---- Weapon discharge. Fire quanta accumulate modulo 16 exactly
        // like the helicopter path; acceptance is cadence-gated per the
        // vehicle weapon table and consumes one quantum per shot. The
        // trigger-held term substitutes for quanta WITHOUT banking one -
        // decrementing an empty lane would wrap the nibble to 15 and
        // keep firing long after release. The discharge constructors read
        // the AI lane's target link, so the lane mirrors the player target
        // lock here. The selected roster entry owns the constructor family
        // through its discharge kind - one move verb can carry a composite
        // multi-system loadout.
        ai_state.target = self.current_target;
        // Selection snap: a vehicle whose table lacks the inherited default
        // (missile-only carriers start life with Cannon selected, which no
        // entry claims) falls through to its first real system instead of
        // a dead trigger.
        if !profile.weapons.is_empty()
            && !profile.weapons.iter().any(|entry| entry.slot == self.selected_weapon)
        {
            self.selected_weapon = profile.weapons[0].slot;
        }
        if let Some(entry) = profile
            .weapons
            .iter()
            .find(|entry| entry.slot == self.selected_weapon)
        {
            // Cadence is a spacing measure from the slot's last accepted
            // discharge, not an absolute phase window: absolute phase
            // makes a slow-cadence weapon (the ATGM at 48 ticks) wait up
            // to a full cadence after the trigger press for its first
            // round, which reads as input lag. First use fires
            // immediately; held fire re-opens after the roster spacing.
            let cadence = i64::from(entry.cadence_ticks.max(1));
            let cadence_open = match player_ground.last_fire_ticks[entry.slot.index()] {
                None => true,
                Some(last) => self.tick.saturating_sub(last) >= cadence,
            };
            // Quanta banking only exists while the weapon is ready.
            // Presses during the reload are dropped outright - banking
            // them into the nibble would queue a shot the driver never
            // asked for, fired silently the moment the cadence opens
            // (the slow-gun double-shot). Held-trigger continuous fire is
            // unaffected: it reads the held lane, not the bank.
            if cadence_open {
                self.fire_quanta = (self.fire_quanta + trigger_events) & 15;
            } else {
                self.fire_quanta = 0;
            }
            if cadence_open
                && (self.fire_quanta != 0 || trigger_held)
                && self.weapons.ammunition(entry.slot) > 0
            {
                player_ground.last_fire_ticks[entry.slot.index()] = Some(self.tick);
                // Every accepted shot clears ALL banked quanta. Keyboard
                // auto-repeat banks press events into the nibble faster
                // than any cadence can drain them, and the held-trigger
                // term already covers continuous fire - so a banked
                // remainder is pure phantom fire after release (the
                // 17-round cannon burst, and the same failure for slow
                // ordnance would dribble missiles for minutes).
                self.fire_quanta = 0;
                if !self.infinite_ammo() {
                    self.weapons.consume(entry.slot, 1);
                }
                if let Some((projectile, missile_guidance)) =
                    self.ground_weapon_spawn(
                        index,
                        &object,
                        &ai_state,
                        collision_snapshot,
                        Some(entry.discharge),
                        Some(entry.muzzle_velocity),
                        Some(entry.damage),
                    )
                {
                    ai_state.barrel_parity = !ai_state.barrel_parity;
                    // Multi-barrel mounts walk one mount per accepted shot;
                    // the modulo against the roster table length happens at
                    // the muzzle evaluation, so the lane is a plain
                    // wrapping cursor here.
                    ai_state.mount_cursor = ai_state.mount_cursor.wrapping_add(1);
                    if ai_state.barrel_parity {
                        ai_state.recoil_primary = 4;
                    } else {
                        ai_state.recoil_secondary = 4;
                    }
                    let (discharge_weapon, _) = Self::discharge_resolution(&ai_state, Some(entry.discharge));
                    if let Some(spec) = ground_direct_fire_sound(discharge_weapon) {
                        self.positional_sound_events.push(PositionalSoundEvent {
                            spec,
                            x: projectile.x,
                            z: projectile.z,
                            alt: projectile.alt,
                            source: None,
                        });
                    }
                    let constructor_behavior = projectile.behavior;
                    if let Some(projectile_id) = self.objects.try_spawn(projectile) {
                        if matches!(
                            constructor_behavior,
                            crate::object::Behavior::Projectile
                                | crate::object::Behavior::Hellfire
                                | crate::object::Behavior::Stinger
                        ) {
                            self.object_sound_loops.insert(
                                object_key(projectile_id.index, projectile_id.generation),
                                MISSILE_OBJECT_SOUND_LOOP,
                            );
                        }
                        self.ordnance_owners.insert(
                            object_key(projectile_id.index, projectile_id.generation),
                            index,
                        );
                        self.ordnance_payloads.insert(
                            object_key(projectile_id.index, projectile_id.generation),
                            entry.damage,
                        );
                        // Enhanced rockets capture the firing lane's live
                        // lock exactly like the helicopter acceptance path:
                        // the in-flight tracker in the projectile tick is
                        // shooter-agnostic, so registration is the whole
                        // feature. Unguided rockets only - guided missiles
                        // carry their own missile-state laws.
                        if self.enhanced_rockets
                            && constructor_behavior == crate::object::Behavior::Projectile
                        {
                            if let Some(target) = self.current_target {
                                self.rocket_guidance.insert(
                                    object_key(projectile_id.index, projectile_id.generation),
                                    target,
                                );
                            }
                        }
                        if let Some(guidance) = missile_guidance {
                            self.missile_states.insert(projectile_id.index, guidance);
                            self.effect_frame_lane.insert(projectile_id.index, 0);
                        }
                    }
                }
            }
        }

        // ---- Beam designator lanes. The helicopter beam-riding machinery
        // reads `dynamics.beam_pitch/yaw_offset` as a delta from the
        // launcher's own attitude. A ground vehicle's beam is its barrel
        // sightline, so maintain those lanes as the composed hull+turret
        // direction minus the hull attitude: the missile capture then works
        // unchanged for either platform. The Euler extraction is the same
        // one the player rocket fire direction uses, so beam, reticle, and
        // unguided discharge agree on any slope. Whatever moves the barrel -
        // manual trim, lock-on baseline tracking, recentering - moves the
        // beam with it, which is exactly the SACLOS contract.
        // ATGM capability is platform data even when the weapon is not the
        // active selection: the HUD uses the same beam-riding label/pipper
        // contract as the aircraft implementation, while the ground scan
        // turn owns the designator lanes directly.
        let atgm_capable = profile
            .weapons
            .iter()
            .any(|entry| entry.discharge == crate::vehicle::GroundDischargeKind::Atgm);
        let mut beam_flags = if atgm_capable {
            crate::helicopter_dynamics::BEAM_FLAG_CAPABLE
        } else {
            0
        };
        if let Some(turret) = profile.turret {
            let (dx, dz, dy) = cg_mission::rotate_transform_stack(
                0,
                -0x2000_0000,
                0,
                &[
                    cg_mission::TransformEntry {
                        pitch: object.pitch,
                        roll: object.roll,
                        yaw: object.yaw,
                    },
                    cg_mission::TransformEntry {
                        pitch: 0,
                        roll: 0,
                        yaw: ai_state.actual_turret_yaw,
                    },
                    cg_mission::TransformEntry {
                        pitch: ai_state
                            .actual_turret_pitch
                            .wrapping_add(turret.gun_rest_elevation)
                            as u32,
                        roll: 0,
                        yaw: 0,
                    },
                ],
                3,
            );
            let barrel_yaw = super::bearing32(i64::from(dx), i64::from(dz));
            let horizontal = super::octagonal_hdist(i64::from(dx), i64::from(dz));
            let (barrel_pitch, _) = super::elevation32(i64::from(dy), horizontal);
            // Beam magnetism: the same two-tier aperture the aircraft
            // implementation uses, measured from the barrel direction
            // rather than an airframe boresight. Inside the snap cone the
            // beam sits exactly on the locked target even while the barrel
            // itself is slightly off - servo slew lag, trim, or a maneuvering
            // target - and the player breaks the exact lock simply by
            // trimming the barrel out of the aperture, after which the beam
            // is the bare sightline again. Target-memory mode deliberately
            // receives no assistance, matching the aircraft contract. The
            // correction is measured from the ATGM rail muzzle so a snapped
            // beam line passes through the target from the same origin the
            // in-flight capture uses.
            let live_lock = self
                .current_target
                .filter(|target| {
                    self.objects.get(*target).is_some_and(|target_object| target_object.alive)
                });
            let magnetism = if atgm_capable && !self.tm_memory_mode {
                live_lock
                    .and_then(|target_id| {
                        let target_object = self.objects.get(target_id)?;
                        let muzzle = self.ground_muzzle_position(
                            index,
                            &object,
                            &ai_state,
                            GroundWeapon::Gun3,
                        );
                        let target_centre = self
                            .collision_profile_at(target_id.index, target_object)
                            .vertical_center();
                        ordnance::beam_magnetism_solution(
                            muzzle.0,
                            muzzle.1,
                            muzzle.2,
                            barrel_pitch as u32,
                            barrel_yaw,
                            target_object.x,
                            target_object.z,
                            target_object.alt + target_centre,
                        )
                    })
            } else {
                None
            };
            if live_lock.is_some() {
                beam_flags |= crate::helicopter_dynamics::BEAM_FLAG_LOCK;
            }
            if let Some((_, _, snapped)) = magnetism {
                beam_flags |= crate::helicopter_dynamics::BEAM_FLAG_ASSIST;
                if snapped {
                    beam_flags |= crate::helicopter_dynamics::BEAM_FLAG_SNAP;
                }
            }
            let (desired_magnetism_pitch, desired_magnetism_yaw) =
                magnetism.map(|(pitch, yaw, _)| (pitch, yaw)).unwrap_or((0, 0));
            player_ground.beam_magnetism_pitch = chase_gun_servo(
                player_ground.beam_magnetism_pitch,
                desired_magnetism_pitch,
                ordnance::BEAM_SERVO_BAND,
                ordnance::BEAM_SERVO_SLEW,
            );
            player_ground.beam_magnetism_yaw = chase_gun_servo(
                player_ground.beam_magnetism_yaw,
                desired_magnetism_yaw,
                ordnance::BEAM_SERVO_BAND,
                ordnance::BEAM_SERVO_SLEW,
            );
            object.dynamics.beam_yaw_offset = barrel_yaw
                .wrapping_sub(object.yaw)
                .wrapping_add(player_ground.beam_magnetism_yaw as u32)
                as i32;
            object.dynamics.beam_pitch_offset = (barrel_pitch as u32)
                .wrapping_sub(object.pitch)
                .wrapping_add(player_ground.beam_magnetism_pitch as u32)
                as i32;
        }
        object.dynamics.beam_flags = beam_flags;

        // ---- Chassis integration. Terrain contact/alignment runs every
        // tick for the manually driven vehicle (the NPC 16-tick cadence is
        // a route-controller artifact the player path does not share);
        // route control and obstacle avoidance are skipped entirely.
        self.integrate_player_ground_chassis(index, &mut object, &mut ai_state, &profile);

        // ---- Object collision response (spec §2.4). Positional
        // separation plus speed loss: the chassis rewrites vx/vz every
        // tick, so the helicopter momentum impulse cannot persist here.
        if self.collisions_enabled {
            self.resolve_player_ground_collision(index, &mut object, &mut ai_state, &profile);
        }

        // The persistent positional loop is simulation-output state in the
        // oracle's object sound arrays. Binding it here makes local and
        // remote players share the same chassis-specific vehicle loop through
        // the ordinary object-loop scanner and network object projection.
        self.object_sound_loops.insert(
            record_key,
            ground_vehicle_motion_sound_loop(ai_state.actual_speed),
        );

        if let Some(object_slot) = self.objects.get_mut_index(index) {
            *object_slot = object;
        }
        self.ground_ai.insert(record_key, ai_state);
        self.player_ground.insert(record_key, player_ground);
    }

    /// Player arcade chassis integration (spec §4.3): the stock circular-
    /// arc/tracked math reused with a signed speed lane. Signedness gives
    /// true reverse - reverse arcs mirror naturally through the linear
    /// speed products, which is also the locked reverse-steering-inversion
    /// behavior for the wheeled chassis. Terrain alignment uses the same
    /// bilinear probe as the NPC path.
    fn integrate_player_ground_chassis(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut GroundAiState,
        profile: &crate::vehicle::GroundVehicleProfile,
    ) {
        // The integration itself is the shared free function so client-side
        // multiplayer prediction reproduces the chassis bit-exactly; this
        // method only resolves the sim-local services. Terrain alignment is
        // gated on flight services exactly like the pre-extraction body.
        let horizontal_radius = self.collision_profile_at(index, object).horizontal_radius;
        let contact_probe = self.flight.as_ref().map(|services| {
            self.ground_contact_height
                .as_deref()
                .unwrap_or(&*services.terrain_height) as &dyn Fn(i32, i32) -> i32
        });
        player_ground_chassis_tick(object, ai_state, profile, horizontal_radius, contact_probe);
    }

    /// Player ground vehicle object collision response (spec §2.4). The
    /// narrow phase is the shared type-record cylinder test exactly as the
    /// helicopter scan runs it; the response cannot be a velocity impulse
    /// because the arcade chassis rewrites `vx/vz` from the speed lane
    /// every tick. Instead the vehicle is positionally separated along the
    /// collision bearing by the penetration depth - circular cylinders make
    /// continued contact slide around the victim naturally - the speed lane
    /// decays sharply while contact persists, and deep overlap applies the
    /// oracle's fixed cadenced damage pulses scaled by the roster's
    /// per-vehicle multiplier. First hit in scan order wins, no
    /// nearest-victim search, matching the oracle scan.
    fn resolve_player_ground_collision(
        &mut self,
        index: u32,
        object: &mut crate::object::Object,
        ai_state: &mut GroundAiState,
        profile: &crate::vehicle::GroundVehicleProfile,
    ) {
        let subject_profile = self.collision_profile_at(index, object);
        let mut hit: Option<(u32, i64, bool, i64, u32)> = None;
        for (victim_index, candidate) in self.objects.iter_indexed() {
            if victim_index == index || !candidate.alive || !candidate.is_collidable() {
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
            let victim_profile = self.collision_profile_at(victim_index, candidate);
            let delta_x = i64::from(position_delta32(object.x, candidate.x));
            let delta_z = i64::from(position_delta32(object.z, candidate.z));
            let delta_y = i64::from(position_delta32(object.alt, candidate.alt));
            if collision_cylinder_hit(delta_x, delta_z, delta_y, subject_profile, victim_profile, false)
                .is_none()
            {
                continue;
            }
            // Refined oriented-rectangle test. The oracle cylinder inflates
            // every hull to a circle of its longest half-extent, so driving
            // alongside a tank reads as contact a full half-length clear of
            // its flank - the "stuck against a husk I am nowhere near"
            // defect. The victim's box is evaluated in its own yaw frame
            // with the subject approximated by its narrow half-extent; the
            // separation axis is the shallower of the two overlaps, which
            // is also what keeps glancing contact sliding instead of
            // bouncing.
            //
            // Both boxes are biased inward of the raw model bounds: the
            // 3DO bounding volume reaches the most extreme vertex of every
            // antenna, barrel tip, and fender corner, so collision at the
            // raw bounds reads as contact visibly clear of the hull. The
            // proportional inset keeps the box snug inside the visual
            // object at every scale - the feel bias is deliberate, and the
            // player can always grind a hull, just not thin air near it.
            let victim_yaw = candidate.yaw;
            let sin_yaw = crate::flight::oracle_sin(victim_yaw);
            let cos_yaw = crate::flight::oracle_cos(victim_yaw);
            let dx32 = delta_x as i32;
            let dz32 = delta_z as i32;
            // Victim frame: forward F = (-sin, -cos), right R = (-cos, sin)
            // in world (x, z) — the same unit-vector convention the chassis
            // integration uses.
            let local_forward = -(i64::from(crate::flight::fmul31(dx32, sin_yaw))
                + i64::from(crate::flight::fmul31(dz32, cos_yaw)));
            let local_side = -i64::from(crate::flight::fmul31(dx32, cos_yaw))
                + i64::from(crate::flight::fmul31(dz32, sin_yaw));
            let subject_radius = (subject_profile.half_width.max(1)
                * i64::from(COLLISION_BOX_INWARD_NUMERATOR))
                >> COLLISION_BOX_INWARD_SHIFT;
            let victim_half_width_inset = (victim_profile.half_width
                * i64::from(COLLISION_BOX_INWARD_NUMERATOR))
                >> COLLISION_BOX_INWARD_SHIFT;
            let victim_half_length_inset = (victim_profile.half_length
                * i64::from(COLLISION_BOX_INWARD_NUMERATOR))
                >> COLLISION_BOX_INWARD_SHIFT;
            let inflated_half_width = victim_half_width_inset + subject_radius;
            let inflated_half_length = victim_half_length_inset + subject_radius;
            let overlap_side = inflated_half_width - local_side.abs();
            let overlap_forward = inflated_half_length - local_forward.abs();
            if overlap_side <= 0 || overlap_forward <= 0 {
                continue;
            }
            // Separate along the shallower axis: pushing out the long way
            // is what teleports the vehicle across the hull.
            let (penetration, along_side, sign) = if overlap_side < overlap_forward {
                (overlap_side, true, if local_side >= 0 { 1i64 } else { -1i64 })
            } else {
                (overlap_forward, false, if local_forward >= 0 { 1i64 } else { -1i64 })
            };
            hit = Some((victim_index, penetration, along_side, sign, victim_yaw));
            break;
        }
        let Some((victim_index, penetration, along_side, sign, victim_yaw)) = hit else {
            return;
        };
        // Positional separation: the overlap depth along the chosen victim
        // axis, rotated back to world through the same fixed-point
        // unit-vector products the chassis integration uses.
        let directed = penetration * sign;
        let directed32 = directed.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let sin_yaw = crate::flight::oracle_sin(victim_yaw);
        let cos_yaw = crate::flight::oracle_cos(victim_yaw);
        let (push_x, push_z) = if along_side {
            // Right axis R = (-cos, sin).
            (
                -i64::from(crate::flight::fmul31(directed32, cos_yaw)),
                i64::from(crate::flight::fmul31(directed32, sin_yaw)),
            )
        } else {
            // Forward axis F = (-sin, -cos).
            (
                -i64::from(crate::flight::fmul31(directed32, sin_yaw)),
                -i64::from(crate::flight::fmul31(directed32, cos_yaw)),
            )
        };
        object.x = wrapped_position_add(object.x, push_x);
        object.z = wrapped_position_add(object.z, push_z);
        // Speed loss is a hard stop: the lane is the chassis' commanded
        // velocity rather than a measured one, so zeroing it on contact
        // keeps the speedometer honest against a blocked vehicle and the
        // acceleration servo re-spools cleanly once the driver steers
        // clear.
        // Capture the impact speed before the stop: ramming damage scales
        // with how hard the vehicle was going, not how deep the shallow
        // axis reads (the oriented resolution keeps that depth small by
        // construction even in a genuine high-speed impact).
        let impact_speed = ai_state.actual_speed.abs();
        ai_state.actual_speed = 0;
        // Damage pulses on the oracle cadence: deep overlap (spawn/debris
        // intersection) or a fast impact, every fourth master tick. The
        // subject pulse scales by the roster multiplier in 16.16 fixed
        // point; the victim keeps the fixed oracle pulse.
        let victim_half_width = self
            .objects
            .get_index(victim_index)
            .map(|victim| {
                (self.collision_profile_at(victim_index, victim).half_width
                    * i64::from(COLLISION_BOX_INWARD_NUMERATOR))
                    >> COLLISION_BOX_INWARD_SHIFT
            })
            .unwrap_or(0);
        let deep_overlap = penetration >= victim_half_width / 2;
        let hard_impact = impact_speed >= profile.drive.max_forward_speed / 4;
        let damaging = (deep_overlap || hard_impact) && (self.tick + 1) & 3 == 0;
        if damaging {
            let subject_pulse =
                self.modified_hull_damage(index, 2) * i64::from(profile.collision_damage_scale) / 65536;
            object.hull -= subject_pulse;
            object.damage += subject_pulse;
            if let Some(unit) = object.unit {
                if unit.0 < 64 {
                    self.unit_attacked[unit.0 as usize] = 1;
                }
            }
            let victim_pulse = self.modified_hull_damage(victim_index, 2);
            if let Some(victim) = self.objects.get_mut_index(victim_index) {
                victim.hull -= victim_pulse;
                victim.damage += victim_pulse;
                if let Some(unit) = victim.unit {
                    if unit.0 < 64 {
                        self.unit_attacked[unit.0 as usize] = 1;
                    }
                }
            }
            self.force_damage_countdown(index);
            self.force_damage_countdown(victim_index);
        }
    }
}
