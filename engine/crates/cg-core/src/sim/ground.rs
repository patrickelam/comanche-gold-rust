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
    fn ground_weapon_spawn(
        &self,
        index: u32,
        object: &crate::object::Object,
        ai_state: &GroundAiState,
        snapshot: &[(u32, i64, i64, i64, crate::object::Behavior, u32)],
    ) -> Option<(crate::object::Object, Option<MissileState>)> {
        let weapon = ai_state.move_verb.weapon();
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
        // Oracle ground-turret discharge position (FUN_0045a0e4 GUN1 /
        // FUN_0045a443 GUN2 / FUN_0045a842 GUN3 tails): the launcher
        // position plus two mount transforms. The part-0 mount table
        // (type +0x30) attachment 0 rotates by hull attitude at depth 1 -
        // GUN1/GUN4 through the non-interpolated 00428b71 helper,
        // GUN2/GUN3 through 00425744 - and the turret mount table
        // (type +0x34) attachment rotates at depth 2 through stack
        // [hull, {0,0,actual turret yaw}]: the rail articulates in yaw
        // only. GUN3 alternates turret attachment (parity & 1) + 2 after
        // toggling its barrel byte; the other bodies index 0.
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
        }
        let aim_yaw = object.yaw.wrapping_add(ai_state.actual_turret_yaw);
        let aim_pitch = (object.pitch as i32).wrapping_add(ai_state.actual_turret_pitch) as u32;

        if weapon == GroundWeapon::Gun3 && ai_state.control & 64 == 0 {
            let mut launcher = object.clone();
            launcher.yaw = aim_yaw;
            launcher.pitch = aim_pitch;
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

        if weapon == GroundWeapon::Gun3 {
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
                    hull: 15,
                    age: 0,
                    vx: object.vx,
                    vz: object.vz,
                    vy: object.vy,
                    pitch: aim_pitch,
                    yaw: aim_yaw,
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
        let (flags, hit_points, inertia_shift) = if weapon == GroundWeapon::Gun2 {
            (object_flags::VALID | object_flags::ORDNANCE, 51, 0)
        } else {
            (object_flags::AIRBORNE, BULLET_PAYLOAD, 1)
        };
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
        let candidates: Vec<(u32, u32)> = self
            .objects
            .iter_indexed()
            .filter(|(index, object)| {
                object.behavior == crate::object::Behavior::Vehicle
                    && (!freeze_to_dynamic_slots || *index < 10)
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
                        self.ground_weapon_spawn(index, &object, &ai_state, collision_snapshot)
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
}
